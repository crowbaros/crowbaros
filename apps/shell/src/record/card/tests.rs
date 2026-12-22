// SPDX-License-Identifier: MIT
use std::{
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::UnixListener,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use crowbar_protocol::recorder::{Ending, Request, Saved, Source, State, Target};
use crowbar_ui::{TreeReport, assert_window_tree};
use gpui::{ClipboardEntry, DisplayId, Entity, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

use super::{Fate, GONE, RETRY, RecordingCard};
use crate::{
    compositor::{Client as WindowClient, Snapshot},
    events::Event,
    launcher_client::LauncherClient,
    model::Model,
    record::tests::{OTHER, second_display},
    recorder::{self, Place, Started},
    result_card::IDLE,
    tests::test_model,
};

const PATH: &str = "/home/p/Videos/Recordings/recording-20261221-120000.mp4";
const NAME: &str = "recording-20261221-120000.mp4";
const LATER: &str = "/home/p/Videos/Recordings/recording-20261221-130000.mp4";
const DETAILS: &str = "Recording saved · 01:23 · 12.3 MB";

type Asked = Arc<Mutex<Vec<Value>>>;

/// A launcher service that keeps what it is asked and answers with `answer`.
fn launcher(answer: impl Fn(&Value) -> Value + Send + 'static) -> (LauncherClient, Asked) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let asked = Asked::default();
    let kept = asked.clone();
    std::thread::spawn(move || {
        let _dir = dir;
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let reply = answer(&request);
            kept.lock().unwrap().push(request);
            let _ = writeln!(&stream, "{reply}");
        }
    });
    (LauncherClient::with_socket(socket), asked)
}

fn stills(request: &Value) -> Value {
    let picture = image::RgbaImage::from_pixel(32, 18, image::Rgba([40, 120, 200, 255]));
    let png = crowbar_ui::quote::png(&picture, "").unwrap().data_base64;
    let stills: Vec<_> = (0..request["count"].as_u64().unwrap())
        .map(|n| json!({"at_ms": n * 27_000, "png_base64": png}))
        .collect();
    json!({"ok": true, "missing": false, "duration_ms": 83_400, "stills": stills})
}

fn works(request: &Value) -> Value {
    match request["op"].as_str() {
        Some("recording_stills") => stills(request),
        Some("find_recording") => json!({"ok": true, "missing": false}),
        _ => json!({"ok": true}),
    }
}

/// What a launcher says of a recording whose file is gone.
fn missing(request: &Value) -> Value {
    match request["op"].as_str() {
        Some("recording_stills") => json!({"ok": true, "missing": true, "stills": []}),
        Some("find_recording") => json!({"ok": true, "missing": true}),
        _ => fails(request),
    }
}

fn fails(_: &Value) -> Value {
    json!({"ok": false, "error": "No."})
}

fn saved(ending: Ending) -> Saved {
    Saved {
        path: PATH.into(),
        bytes: 12_345_678,
        ending,
    }
}

fn desk(launcher: LauncherClient, cx: &mut TestAppContext) -> Entity<Model> {
    cx.update(crowbar_ui::load_fonts);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = test_model(launcher, cx);
    model.update(cx, |m, _| m.snapshot.connected = true);
    model
}

fn happens(model: &Entity<Model>, event: Event, cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::handle_events(model, vec![event], cx);
    });
    cx.run_until_parked();
}

fn finish(model: &Entity<Model>, ending: Ending, cx: &mut TestAppContext) {
    happens(model, Event::Recorder(recorder::Event::Saved(saved(ending))), cx);
}

fn card(model: &Entity<Model>, cx: &TestAppContext) -> Option<VisualTestContext> {
    let handle = model.read_with(cx, |m, _| m.screenshot_notice)?;
    handle.downcast::<RecordingCard>()?;
    let win = VisualTestContext::from_window(handle, cx);
    win.simulate_resize(size(px(384.), px(72.)));
    win.run_until_parked();
    Some(win)
}

fn view(model: &Entity<Model>, cx: &TestAppContext) -> gpui::WindowHandle<RecordingCard> {
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    handle.downcast::<RecordingCard>().unwrap()
}

fn says(win: &mut VisualTestContext, words: &str) -> TreeReport {
    let tree = assert_window_tree(win);
    assert!(tree.find(Role::Status, words).is_some(), "{words}: {:?}", tree.controls);
    tree
}

fn click(win: &mut VisualTestContext, label: &'static str) {
    let at = win.debug_bounds(label).unwrap().center();
    win.simulate_click(at, Default::default());
    win.run_until_parked();
}

fn asked(asked: &Asked, op: &str) -> Vec<Value> {
    let asked = asked.lock().unwrap();
    asked.iter().filter(|request| request["op"] == op).cloned().collect()
}

#[gpui::test]
fn a_saved_recording_shows_its_picture_length_size_and_actions(cx: &mut TestAppContext) {
    let (client, heard) = launcher(works);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    let mut win = card(&model, cx).unwrap();
    for width in [384., 312., 205.] {
        win.simulate_resize(size(px(width), px(72.)));
        win.run_until_parked();
        assert!(win.debug_bounds("Recording thumbnail").is_some());
        let tree = says(&mut win, DETAILS);
        for action in ["Open", "Copy", "Trim", "Ask", "Delete", "Close"] {
            assert!(
                !tree.find(Role::Button, action).unwrap().disabled,
                "{action} at {width}"
            );
        }
    }
    assert!(win.update(|w, cx| w.focused(cx).is_none()));
    let view = win.windows()[0].downcast::<RecordingCard>().unwrap();
    assert!(view.read_with(cx, |s, _| s.picture.is_some()).unwrap());
    let read = json!({"op": "recording_stills", "name": NAME, "count": 1, "edge": 240});
    assert_eq!(asked(&heard, "recording_stills"), [read]);
}

#[gpui::test]
fn a_recording_that_cannot_be_read_keeps_its_card_and_actions(cx: &mut TestAppContext) {
    let pictureless = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") => json!({"ok": true, "missing": false, "duration_ms": 83_400, "stills": []}),
        _ => json!({"ok": true}),
    };
    let unreadable = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") => json!({"ok": true, "missing": false, "stills": []}),
        _ => json!({"ok": true}),
    };
    let busy = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") => json!({"ok": false, "error": "The launcher service is busy"}),
        _ => works(request),
    };
    let garbled = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") => {
            json!({"ok": true, "missing": false, "duration_ms": 83_400, "stills": [{"at_ms": 0, "png_base64": "bm90IGEgcG5n"}]})
        }
        _ => json!({"ok": true}),
    };
    let short = "Recording saved · 12.3 MB";
    for ((client, heard), words) in [
        (launcher(pictureless), DETAILS),
        (launcher(unreadable), short),
        (launcher(busy), short),
        (launcher(garbled), DETAILS),
        ((LauncherClient::default(), Asked::default()), short),
    ] {
        let there = client.is_configured();
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        let mut win = card(&model, cx).unwrap();
        assert!(win.debug_bounds("Recording thumbnail").is_some());
        says(&mut win, words);
        if there {
            click(&mut win, "Open");
            assert_eq!(asked(&heard, "open_file"), [json!({"op": "open_file", "path": PATH})]);
            assert!(card(&model, cx).is_none());
        }
    }
}

#[gpui::test]
fn each_way_a_recording_ends_is_said_in_words_of_its_own(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    let mut said = std::collections::BTreeSet::new();
    for ending in [
        Ending::Stopped,
        Ending::Locked,
        Ending::WindowClosed,
        Ending::DisplayRemoved,
        Ending::LowDisk,
        Ending::Failed,
        Ending::Interrupted,
    ] {
        finish(&model, ending, cx);
        let words = super::ending(ending);
        says(&mut card(&model, cx).unwrap(), &format!("{words} · 01:23 · 12.3 MB"));
        assert!(said.insert(words), "{words}");
    }
}

#[gpui::test]
fn a_recording_the_lock_ended_has_its_card_on_unlock(cx: &mut TestAppContext) {
    let (client, heard) = launcher(works);
    let model = desk(client, cx);
    happens(&model, Event::Lock(true), cx);
    finish(&model, Ending::Locked, cx);
    assert!(card(&model, cx).is_none());
    assert!(heard.lock().unwrap().is_empty(), "nothing is read while locked");
    happens(&model, Event::Lock(false), cx);
    says(&mut card(&model, cx).unwrap(), "Desktop locked · 01:23 · 12.3 MB");
    assert!(model.read_with(cx, |m, _| m.recording.waiting.is_none()));
}

#[gpui::test]
fn a_card_that_is_up_when_the_desktop_locks_comes_back_unless_its_file_went(cx: &mut TestAppContext) {
    for deleted in [false, true] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        let mut win = card(&model, cx).unwrap();
        if deleted {
            click(&mut win, "Delete");
        }
        happens(&model, Event::Lock(true), cx);
        assert!(card(&model, cx).is_none());
        happens(&model, Event::Lock(false), cx);
        assert_eq!(card(&model, cx).is_some(), !deleted);
        cx.executor().advance_clock(IDLE);
        cx.run_until_parked();
        assert!(card(&model, cx).is_none());
        happens(&model, Event::Lock(true), cx);
        happens(&model, Event::Lock(false), cx);
        assert!(card(&model, cx).is_none(), "a card that had its time stays away");
    }
}

#[gpui::test]
fn trim_names_the_recording_and_closes_the_card_once_viewer_starts(cx: &mut TestAppContext) {
    let stuck = |request: &Value| match request["op"].as_str() {
        Some("trim_recording") => fails(request),
        _ => works(request),
    };
    for ((client, heard), works) in [(launcher(works), true), (launcher(stuck), false)] {
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        click(&mut card(&model, cx).unwrap(), "Trim");
        assert_eq!(
            asked(&heard, "trim_recording"),
            [json!({"op": "trim_recording", "name": NAME})]
        );
        assert_eq!(card(&model, cx).is_none(), works);
        if !works {
            says(&mut card(&model, cx).unwrap(), "Trim failed");
        }
    }
}

/// A display under 360 px has the text at its usual size, so the narrow card never has larger.
#[gpui::test]
fn every_action_has_room_for_its_whole_name_at_each_width_and_text_size(cx: &mut TestAppContext) {
    use crate::ui::text_sizes;
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    let mut win = card(&model, cx).unwrap();
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (pixels, narrow) in [(11, false), (13, false), (20, false), (13, true)] {
        let p = text_sizes::set(&model, pixels, cx);
        let width = if narrow { px(352.) } else { p.grow(384.) };
        win.simulate_resize(size(width, p.grow(72.)));
        win.run_until_parked();
        let mut last = px(0.);
        for action in ["Open", "Copy", "Trim", "Ask", "Delete"] {
            let button = win.debug_bounds(action).unwrap();
            let name = text_sizes::shaped(&mut win, action, p.interface.font(), p.interface.px(13.));
            let room = f64::from(f32::from(button.size.width)) * scale;
            assert!(
                name <= room,
                "{action} is {name} in {room} at {pixels} px, {width:?} wide"
            );
            assert!(
                button.left() >= last && button.right() <= width,
                "{action} at {pixels} px"
            );
            last = button.right();
        }
    }
}

#[gpui::test]
fn copy_offers_the_file_itself(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    let mut win = card(&model, cx).unwrap();
    click(&mut win, "Copy");
    says(&mut win, "Recording copied");
    let item = cx.read_from_clipboard().unwrap();
    let offered: Vec<_> = item
        .entries()
        .iter()
        .map(|entry| match entry {
            ClipboardEntry::Mime(kind, bytes) => (*kind, bytes.clone()),
            _ => panic!("Expected files"),
        })
        .collect();
    assert_eq!(offered, crowbar_fs::file_selection([Path::new(PATH)], false));
}

#[gpui::test]
fn delete_moves_the_file_to_trash_and_says_so_or_leaves_everything(cx: &mut TestAppContext) {
    let stuck = |request: &Value| match request["op"].as_str() {
        Some("trash_recording") => fails(request),
        _ => works(request),
    };
    for ((client, heard), works) in [(launcher(works), true), (launcher(stuck), false)] {
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        let mut win = card(&model, cx).unwrap();
        click(&mut win, "Delete");
        let request = json!({"op": "trash_recording", "name": NAME});
        assert_eq!(asked(&heard, "trash_recording"), [request]);
        let tree = says(
            &mut win,
            if works {
                "Moved to Trash"
            } else {
                "Could not move to Trash"
            },
        );
        for action in ["Open", "Copy", "Trim", "Ask", "Delete"] {
            assert_eq!(tree.find(Role::Button, action).is_some(), !works, "{action}");
        }
        assert!(tree.find(Role::Button, "Close").is_some());
    }
}

#[gpui::test]
fn ask_opens_a_quote_to_review_and_stages_nothing_before_a_yes(cx: &mut TestAppContext) {
    let pictureless = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") if request["count"] != 1 => json!({"ok": true, "missing": false, "stills": []}),
        _ => works(request),
    };
    for ((client, heard), pictures) in [(launcher(works), 4), (launcher(pictureless), 0)] {
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        click(&mut card(&model, cx).unwrap(), "Ask");
        assert!(card(&model, cx).is_none());
        let read = json!({"op": "recording_stills", "name": NAME, "count": 4, "edge": 1920});
        assert_eq!(asked(&heard, "recording_stills").last(), Some(&read));
        let handle = *cx.windows().last().unwrap();
        let mut quote = VisualTestContext::from_window(handle, cx);
        quote.simulate_resize(size(px(1280.), px(800.)));
        quote.run_until_parked();
        let tree = assert_window_tree(&mut quote);
        assert!(!tree.find(Role::Button, "Stage").unwrap().disabled);
        let shown = format!("{:?}", tree.controls);
        assert!(shown.contains(NAME), "{shown}");
        for at in ["At 00:00", "At 00:27", "At 00:54", "At 01:21"] {
            assert_eq!(shown.contains(at), pictures > 0, "{at}: {shown}");
        }
        let staged = |cx: &TestAppContext| model.read_with(cx, |m, _| m.agent.total_staged_quotes());
        assert_eq!(staged(cx), 0);
        if pictures == 0 {
            quote.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert_eq!(staged(cx), 0);
            continue;
        }
        quote.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        let staged = model.read_with(cx, |m, _| {
            assert!(!m.agent.state().sending());
            m.agent.render_snapshot().staged_quotes
        });
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].images.len(), pictures);
        let message = crate::agent::controller::compose_message_with_quotes(&staged, "What happens here?");
        assert!(message.contains(&format!("file: {PATH}")), "{message}");
        assert!(
            message.contains("Screen recording, 01:23 long. Stills from 00:00, 00:27, 00:54, 01:21."),
            "{message}"
        );
    }
}

#[gpui::test]
fn a_card_waits_for_its_first_reading_and_then_has_its_whole_time(cx: &mut TestAppContext) {
    for ((client, _), read) in [
        (launcher(works), true),
        ((LauncherClient::default(), Asked::default()), false),
    ] {
        let model = desk(client, cx);
        cx.update(|cx| {
            let told = Event::Recorder(recorder::Event::Saved(saved(Ending::Stopped)));
            crate::handle_events(&model, vec![told], cx);
        });
        let view = view(&model, cx);
        assert!(view.read_with(cx, |s, _| s.card.is_held()).unwrap());
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(!s.card.is_held());
            assert_eq!(s.picture.is_some(), read);
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(IDLE.as_secs() - 1));
        cx.run_until_parked();
        assert!(card(&model, cx).is_some());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(card(&model, cx).is_none());
    }
}

#[gpui::test]
fn a_reading_that_comes_after_delete_changes_nothing(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    let mut win = card(&model, cx).unwrap();
    let view = view(&model, cx);
    view.update(cx, |s, _, _| (s.length_ms, s.picture) = (None, None))
        .unwrap();
    click(&mut win, "Delete");
    cx.executor().advance_clock(Duration::from_secs(IDLE.as_secs() - 1));
    let picture = crowbar_ui::render_image_from_rgba(1, 1, vec![255; 4]);
    view.update(cx, |s, w, cx| {
        s.take_reading(
            Ok(Some(super::Reading {
                length_ms: Some(83_400),
                picture,
            })),
            w,
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    says(&mut win, "Moved to Trash");
    view.read_with(cx, |s, _| assert!(s.picture.is_none() && s.length_ms.is_none()))
        .unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(card(&model, cx).is_none());
}

/// The card says that the file is gone, offers nothing more, and closes in its time.
fn is_gone(model: &Entity<Model>, cx: &mut TestAppContext) {
    let mut win = card(model, cx).unwrap();
    let tree = says(&mut win, GONE);
    for action in ["Open", "Copy", "Trim", "Ask", "Delete"] {
        assert!(tree.find(Role::Button, action).is_none(), "{action}");
    }
    cx.executor().advance_clock(IDLE);
    cx.run_until_parked();
    assert!(card(model, cx).is_none(), "it closes");
}

#[gpui::test]
fn a_file_that_went_is_said_to_be_gone_by_whatever_finds_out(cx: &mut TestAppContext) {
    for action in [
        None,
        Some("Open"),
        Some("Copy"),
        Some("Trim"),
        Some("Ask"),
        Some("Delete"),
    ] {
        let gone = Arc::new(Mutex::new(action.is_none()));
        let now = gone.clone();
        let (client, _) = launcher(move |request| {
            if *now.lock().unwrap() {
                missing(request)
            } else {
                works(request)
            }
        });
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        if let Some(action) = action {
            let before = gpui::ClipboardItem::new_string("Kept".into());
            cx.write_to_clipboard(before.clone());
            *gone.lock().unwrap() = true;
            let windows = cx.windows().len();
            click(&mut card(&model, cx).unwrap(), action);
            assert_eq!(cx.windows().len(), windows, "{action} opens nothing");
            assert_eq!(cx.read_from_clipboard(), Some(before), "{action} leaves the clipboard");
        }
        is_gone(&model, cx);
    }
}

#[gpui::test]
fn a_first_reading_that_finds_nothing_has_the_last_word_over_an_action(cx: &mut TestAppContext) {
    let failing = |request: &Value| match request["op"].as_str() {
        Some("recording_stills") if request["count"] == 1 => stills(request),
        _ => fails(request),
    };
    for (action, (client, _)) in [("Copy", launcher(works)), ("Open", launcher(failing))] {
        for reading_first in [false, true] {
            let model = desk(client.clone(), cx);
            finish(&model, Ending::Stopped, cx);
            let mut win = card(&model, cx).unwrap();
            let view = view(&model, cx);
            view.update(cx, |s, _, _| s.card = crate::result_card::Card::new(None).held())
                .unwrap();
            let read = |cx: &mut TestAppContext| view.update(cx, |s, w, cx| s.take_reading(Ok(None), w, cx)).unwrap();
            if reading_first {
                view.update(cx, |s, w, cx| {
                    let action = if action == "Copy" {
                        super::Action::Copy
                    } else {
                        super::Action::Open
                    };
                    s.perform(action, w, cx);
                    s.take_reading(Ok(None), w, cx);
                })
                .unwrap();
                cx.run_until_parked();
            } else {
                click(&mut win, action);
                read(cx);
            }
            is_gone(&model, cx);
        }
    }
}

#[gpui::test]
fn an_action_that_finds_nothing_lets_a_held_card_go(cx: &mut TestAppContext) {
    let (client, _) = launcher(missing);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    view(&model, cx)
        .update(cx, |s, w, cx| {
            s.fate = Fate::There;
            s.card = crate::result_card::Card::new(None).held();
            s.perform(super::Action::Ask, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    is_gone(&model, cx);
}

#[gpui::test]
fn one_card_is_up_at_a_time_whatever_it_is_for(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    cx.update(|cx| crate::screenshot::status(&model, "Words", cx));
    cx.run_until_parked();
    assert!(card(&model, cx).is_none());
    assert_eq!(cx.windows().len(), 1);
    finish(&model, Ending::Stopped, cx);
    finish(&model, Ending::Stopped, cx);
    assert!(card(&model, cx).is_some());
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn a_shell_that_has_not_heard_of_the_desktop_keeps_the_card_until_it_is_unlocked(cx: &mut TestAppContext) {
    for locked_first in [true, false] {
        let (client, heard) = launcher(works);
        let model = desk(client, cx);
        model.update(cx, |m, _| m.snapshot = Snapshot::default());
        finish(&model, Ending::Locked, cx);
        assert!(card(&model, cx).is_none());
        let desktop = |locked| {
            Event::Snapshot(Snapshot {
                connected: true,
                locked,
                ..Snapshot::default()
            })
        };
        if locked_first {
            happens(&model, desktop(true), cx);
            assert!(card(&model, cx).is_none());
        }
        assert!(asked(&heard, "recording_stills").is_empty());
        happens(&model, desktop(false), cx);
        assert!(card(&model, cx).is_some(), "locked first {locked_first}");
    }
}

fn record_on_the_other(model: &Entity<Model>, cx: &mut TestAppContext) {
    let state = State::Recording {
        id: 1,
        target: Target::Display { output: OTHER.into() },
        elapsed_ms: 0,
        paused: false,
        desktop_sound: Source::On,
        microphone: Source::Off,
        camera: Source::Off,
        thread: None,
    };
    happens(model, Event::Recorder(recorder::Event::State(state)), cx);
}

fn shown_on(model: &Entity<Model>, cx: &mut TestAppContext) -> DisplayId {
    card(model, cx).unwrap().update(|w, cx| w.display(cx).unwrap().id())
}

#[gpui::test]
fn the_card_opens_on_the_display_that_was_recorded_and_elsewhere_once_that_is_gone(cx: &mut TestAppContext) {
    for unplugged in [false, true] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        let [first, other] = second_display(&model, 2, cx);
        record_on_the_other(&model, cx);
        if unplugged {
            cx.simulate_display_removed(other);
        }
        finish(&model, Ending::DisplayRemoved, cx);
        assert_eq!(shown_on(&model, cx), if unplugged { first } else { other });
        cx.simulate_display_removed(other);
    }
}

#[gpui::test]
fn a_recovered_recording_leaves_the_one_that_runs_its_display(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    let [_, other] = second_display(&model, 4, cx);
    record_on_the_other(&model, cx);
    finish(&model, Ending::Interrupted, cx);
    assert!(card(&model, cx).is_some());
    model.update(cx, |m, _| m.recording.place = None);
    finish(&model, Ending::Stopped, cx);
    assert_eq!(shown_on(&model, cx), other);
    cx.simulate_display_removed(other);
}

/// How the shell comes to know of the recording of a window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Known {
    /// The person chose the window in the shell's picker, and moved it before the first frame.
    Chosen,
    /// It was begun outside the shell.
    Told,
    /// The connection to the recorder ends and comes back once the window has moved.
    Again,
    /// The shell started while it ran, once the window had moved here from the first display.
    Running,
    /// The recorder told of it before Fulcrum told of the window.
    BeforeTheWindow,
}

#[gpui::test]
fn the_card_opens_where_the_recording_was_started_wherever_its_window_goes(cx: &mut TestAppContext) {
    use Known::*;
    let window = |output: &str| {
        let client = WindowClient {
            address: "0x1".into(),
            output: output.into(),
            ..WindowClient::default()
        };
        Event::Snapshot(Snapshot {
            connected: true,
            clients: vec![client],
            ..Snapshot::default()
        })
    };
    let target = Target::Window { id: "0x1".into() };
    let state = |paused| {
        Event::Recorder(recorder::Event::State(State::Recording {
            id: 1,
            target: target.clone(),
            elapsed_ms: 0,
            paused,
            desktop_sound: Source::On,
            microphone: Source::Off,
            camera: Source::Off,
            thread: None,
        }))
    };
    for known in [Chosen, Told, Again, Running, BeforeTheWindow] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        let [_, other] = second_display(&model, 8, cx);
        if known == Chosen {
            let (client, _sent) = recorder::Client::capture();
            cx.update(|cx| {
                model.update(cx, |m, _| {
                    m.recording.client = client;
                    let place = Place {
                        output: OTHER.into(),
                        display: Some(other),
                    };
                    let area = recorder::Area {
                        display: size(px(1280.), px(800.)),
                        recorded: None,
                    };
                    m.recording.chosen = Some((place, area));
                });
                let start = Request::Start {
                    target: target.clone(),
                    pointer: true,
                    desktop_sound: true,
                    microphone: false,
                };
                super::super::run(&model, recorder::Effect::Send(start), cx);
            });
        } else {
            if known != BeforeTheWindow {
                happens(&model, window(OTHER), cx);
            }
            happens(&model, state(false), cx);
            happens(&model, window(OTHER), cx);
        }
        if known == Again {
            happens(&model, Event::Recorder(recorder::Event::Lost), cx);
        }
        happens(&model, window("Virtual-1"), cx);
        happens(&model, state(true), cx);
        let mark = model.read_with(cx, |m, _| m.recording.place.clone().unwrap().output);
        assert_eq!(mark, "Virtual-1", "{known:?}: the mark follows the window");
        finish(&model, Ending::Stopped, cx);
        assert_eq!(shown_on(&model, cx), other, "{known:?}");
        assert!(model.read_with(cx, |m, _| m.recording.started.is_none()));
        cx.simulate_display_removed(other);
    }
}

#[gpui::test]
fn a_start_that_was_refused_does_not_place_a_later_recording(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    let target = Target::Window { id: "0x1".into() };
    model.update(cx, |m, _| {
        let place = Place {
            output: OTHER.into(),
            display: None,
        };
        m.recording.asking = Some((target, place));
    });
    let start = Request::Start {
        target: Target::Window { id: "0x1".into() },
        pointer: true,
        desktop_sound: true,
        microphone: false,
    };
    happens(&model, Event::Recorder(recorder::Event::Answered(start, Err(None))), cx);
    assert!(model.read_with(cx, |m, _| m.recording.asking.is_none()));
}

#[gpui::test]
fn a_card_whose_window_fulcrum_closes_comes_back_and_one_the_shell_closed_does_not(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    let [first, other] = second_display(&model, 2, cx);
    record_on_the_other(&model, cx);
    finish(&model, Ending::Stopped, cx);
    assert_eq!(shown_on(&model, cx), other);
    cx.simulate_display_removed(other);
    view(&model, cx).update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(card(&model, cx).is_none());
    cx.executor().advance_clock(RETRY);
    cx.run_until_parked();
    assert_eq!(shown_on(&model, cx), first);
    click(&mut card(&model, cx).unwrap(), "Close");
    cx.executor().advance_clock(RETRY * 2);
    cx.run_until_parked();
    assert!(card(&model, cx).is_none());
}

#[gpui::test]
fn a_card_with_no_display_waits_for_one(cx: &mut TestAppContext) {
    let (client, _) = launcher(works);
    let model = desk(client, cx);
    let only = cx.update(|cx| cx.primary_display().unwrap().id());
    cx.simulate_display_removed(only);
    finish(&model, Ending::DisplayRemoved, cx);
    assert!(card(&model, cx).is_none());
    cx.simulate_display_added(only, None);
    happens(&model, Event::Displays(vec!["Virtual-1".into()]), cx);
    says(&mut card(&model, cx).unwrap(), "Display removed · 01:23 · 12.3 MB");
}

#[gpui::test(iterations = 24)]
fn the_newest_recording_has_the_card_however_long_each_display_takes_to_find(cx: &mut TestAppContext) {
    for newest_is_looked_up in [true, false] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        let [first, other] = second_display(&model, 2, cx);
        cx.update(|cx| {
            for (path, looked_up) in [(PATH, true), (LATER, newest_is_looked_up)] {
                model.update(cx, |m, _| {
                    m.recording.started = Some(Started {
                        id: 1,
                        target: Target::Window { id: "0x1".into() },
                        place: Place {
                            output: if looked_up { OTHER } else { "Virtual-1" }.into(),
                            display: (!looked_up).then_some(first),
                        },
                    });
                });
                let told = recorder::Event::Saved(Saved {
                    path: path.into(),
                    ..saved(Ending::Stopped)
                });
                crate::handle_events(&model, vec![Event::Recorder(told)], cx);
            }
        });
        cx.run_until_parked();
        assert_eq!(shown_on(&model, cx), if newest_is_looked_up { other } else { first });
        let path = view(&model, cx)
            .read_with(cx, |s, _| s.finished.saved.path.clone())
            .unwrap();
        assert_eq!(path, LATER);
        assert!(model.read_with(cx, |m, _| m.recording.waiting.is_none()));
        cx.simulate_display_removed(other);
    }
}

/// What the desktop does while a file is on its way to the Trash.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Interruption {
    /// It locks, and is unlocked before the reply comes.
    Unlocked,
    /// It locks, and is unlocked after the reply came.
    Locked,
    /// Fulcrum closes the card's window, and another is open before the reply comes.
    Reopened,
    /// Fulcrum closes the card's window, and the reply comes before another is open.
    Closed,
}

#[gpui::test]
fn what_comes_of_a_delete_is_said_though_the_card_lost_its_window_meanwhile(cx: &mut TestAppContext) {
    use Interruption::*;
    for interruption in [Unlocked, Locked, Reopened, Closed] {
        for works_out in [true, false] {
            let (client, _) = launcher(works);
            let model = desk(client, cx);
            finish(&model, Ending::Stopped, cx);
            view(&model, cx)
                .update(cx, |s, w, cx| {
                    s.fate = Fate::Leaving;
                    s.card.start(super::MOVING, cx);
                    if matches!(interruption, Reopened | Closed) {
                        w.remove_window();
                    }
                })
                .unwrap();
            cx.run_until_parked();
            if matches!(interruption, Unlocked | Locked) {
                happens(&model, Event::Lock(true), cx);
            }
            assert!(card(&model, cx).is_none(), "{interruption:?}");
            let returns = |cx: &mut TestAppContext| {
                if matches!(interruption, Unlocked | Locked) {
                    happens(&model, Event::Lock(false), cx);
                } else {
                    cx.executor().advance_clock(RETRY);
                    cx.run_until_parked();
                }
            };
            let replies = |cx: &mut TestAppContext| {
                let result = if works_out {
                    Ok(super::Outcome::Deleted)
                } else {
                    Err(anyhow::anyhow!("No."))
                };
                cx.update(|cx| super::settle_removal(&model, PATH, result, cx));
                cx.run_until_parked();
            };
            let before_reply = matches!(interruption, Unlocked | Reopened);
            if before_reply {
                returns(cx);
                let tree = says(&mut card(&model, cx).unwrap(), super::MOVING);
                assert!(tree.find(Role::Button, "Delete").unwrap().disabled);
                replies(cx);
            } else {
                replies(cx);
                returns(cx);
            }
            if works_out && !before_reply {
                assert!(card(&model, cx).is_none(), "{interruption:?}");
                assert!(model.read_with(cx, |m, _| m.recording.waiting.is_none()));
                continue;
            }
            let words = if works_out { "Moved to Trash" } else { super::NOT_MOVED };
            let tree = says(&mut card(&model, cx).unwrap(), words);
            assert_eq!(
                tree.find(Role::Button, "Delete").is_some(),
                !works_out,
                "{interruption:?}"
            );
            cx.executor().advance_clock(IDLE);
            cx.run_until_parked();
            assert!(card(&model, cx).is_none(), "it closes in its time");
        }
    }
}

#[gpui::test]
fn a_delete_that_fails_while_the_desktop_is_locked_is_said_on_unlock(cx: &mut TestAppContext) {
    let stuck = |request: &Value| match request["op"].as_str() {
        Some("trash_recording") => fails(request),
        _ => works(request),
    };
    let (client, heard) = launcher(stuck);
    let model = desk(client, cx);
    finish(&model, Ending::Stopped, cx);
    let view = view(&model, cx);
    cx.update(|cx| {
        view.update(cx, |s, w, cx| s.perform(super::Action::Delete, w, cx))
            .unwrap();
        crate::handle_events(&model, vec![Event::Lock(true)], cx);
    });
    cx.run_until_parked();
    assert_eq!(asked(&heard, "trash_recording").len(), 1);
    assert!(card(&model, cx).is_none());
    happens(&model, Event::Lock(false), cx);
    let tree = says(&mut card(&model, cx).unwrap(), super::NOT_MOVED);
    assert!(!tree.find(Role::Button, "Delete").unwrap().disabled);
}

#[gpui::test]
fn a_file_on_its_way_to_the_trash_is_read_only_once_it_is_known_to_stay(cx: &mut TestAppContext) {
    for stays in [true, false] {
        let (client, heard) = launcher(works);
        let model = desk(client, cx);
        cx.update(|cx| {
            model.update(cx, |m, _| {
                m.recording.waiting = Some(recorder::Finished {
                    saved: saved(Ending::Stopped),
                    place: None,
                    removal: recorder::Removal::Moving,
                });
            });
            super::show_waiting(&model, cx);
        });
        cx.run_until_parked();
        let reads = || asked(&heard, "recording_stills").len();
        says(&mut card(&model, cx).unwrap(), super::MOVING);
        assert_eq!(reads(), 0);
        let result = if stays {
            Err(anyhow::anyhow!("No."))
        } else {
            Ok(super::Outcome::Deleted)
        };
        cx.update(|cx| super::settle_removal(&model, PATH, result, cx));
        if stays {
            assert!(view(&model, cx).read_with(cx, |s, _| s.card.is_held()).unwrap());
        }
        cx.run_until_parked();
        assert_eq!(reads(), usize::from(stays));
        let read = view(&model, cx).read_with(cx, |s, _| s.picture.is_some()).unwrap();
        assert_eq!(read, stays);
        cx.executor().advance_clock(IDLE);
        cx.run_until_parked();
        assert!(card(&model, cx).is_none(), "it closes in its time");
    }
}

/// What the shell hears before the answer to a discard that came too late.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Before {
    /// The file, and its card is up.
    Card,
    /// The file, and the display for its card is looked up.
    Waiting,
    /// The file and the lock, which its card waits behind.
    Locked,
    /// Nothing yet.
    Nothing,
}

#[gpui::test]
fn a_discard_that_came_too_late_is_said_on_the_card_which_keeps_its_delete(cx: &mut TestAppContext) {
    for before in [Before::Card, Before::Waiting, Before::Locked, Before::Nothing] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        let ends = || Event::Recorder(recorder::Event::Saved(saved(Ending::WindowClosed)));
        let answered = || Event::Recorder(recorder::Event::SavedFirst(saved(Ending::WindowClosed)));
        let desktop = |locked| {
            Event::Snapshot(Snapshot {
                connected: true,
                locked,
                ..Snapshot::default()
            })
        };
        let mut other = None;
        match before {
            Before::Card => {
                happens(&model, ends(), cx);
                assert!(card(&model, cx).is_some());
                happens(&model, answered(), cx);
            }
            Before::Waiting => {
                let [_, second] = second_display(&model, 2, cx);
                other = Some(second);
                record_on_the_other(&model, cx);
                model.update(cx, |m, _| m.recording.place = None);
                cx.update(|cx| {
                    crate::handle_events(&model, vec![ends()], cx);
                    assert!(model.read(cx).recording.waiting.is_some());
                    crate::handle_events(&model, vec![answered()], cx);
                    assert!(model.read(cx).screenshot_notice.is_none(), "no notice comes before it");
                });
                cx.run_until_parked();
            }
            Before::Locked => {
                happens(&model, desktop(true), cx);
                happens(&model, ends(), cx);
                happens(&model, answered(), cx);
                assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
                happens(&model, desktop(false), cx);
            }
            Before::Nothing => {
                happens(&model, answered(), cx);
                assert!(card(&model, cx).is_none());
                assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
                happens(&model, ends(), cx);
            }
        }
        let mut win = card(&model, cx).unwrap_or_else(|| panic!("{before:?}: no card"));
        let words = "Saved. Too late to discard.";
        let tree = says(&mut win, words);
        let (mut font, size) = model.read_with(cx, |m, _| {
            let interface = &m.palette().interface;
            (interface.font(), interface.px(13.))
        });
        font.weight = model.read_with(cx, |m, _| m.palette().interface.emphasis());
        let wide = crate::ui::text_sizes::shaped(&mut win, words, font, size);
        let room = tree.find(Role::Status, words).unwrap().bounds.unwrap().width();
        assert!(wide <= room, "{wide} px is cut off in {room} px");
        assert!(!tree.find(Role::Button, "Delete").unwrap().disabled, "{before:?}");
        cx.executor().advance_clock(IDLE);
        cx.run_until_parked();
        assert!(card(&model, cx).is_none(), "{before:?}: it closes in its time");
        assert!(model.read_with(cx, |m, _| m.recording.late.is_none()));
        if let Some(other) = other {
            cx.simulate_display_removed(other);
        }
    }
}

#[gpui::test]
fn what_is_said_of_another_recording_is_not_said_on_the_card_that_is_up(cx: &mut TestAppContext) {
    let another = Saved {
        path: "/home/person/Videos/Recordings/another.mp4".into(),
        ..saved(Ending::WindowClosed)
    };
    for (event, words) in [
        (recorder::Event::Discarded, "Recording moved to Trash"),
        (recorder::Event::SavedFirst(another), "Saved. Too late to discard."),
    ] {
        let (client, _) = launcher(works);
        let model = desk(client, cx);
        finish(&model, Ending::Stopped, cx);
        assert!(card(&model, cx).is_some());
        happens(&model, Event::Recorder(event), cx);
        assert!(card(&model, cx).is_none(), "{words}");
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
        let mut win = VisualTestContext::from_window(notice, cx);
        win.simulate_resize(size(px(384.), px(72.)));
        win.run_until_parked();
        let tree = says(&mut win, words);
        assert!(tree.find(Role::Button, "Delete").is_none(), "{words}");
    }
}

#[gpui::test]
fn a_threads_recording_has_no_card_however_it_ends(cx: &mut TestAppContext) {
    let late = Saved {
        path: "/home/p/.local/state/crowbaros/threads/t-1/recordings/recording-20261221-120000.mp4".into(),
        bytes: 7,
        ending: Ending::TurnEnded,
    };
    for (end, said) in [
        (None, None),
        (Some(recorder::Event::Discarded), Some("Recording moved to Trash")),
        (
            Some(recorder::Event::SavedFirst(late)),
            Some("Saved. Too late to discard."),
        ),
    ] {
        let (client, wanted) = launcher(works);
        let model = desk(client, cx);
        let running = State::Recording {
            id: 1,
            target: Target::Display { output: OTHER.into() },
            elapsed_ms: 0,
            paused: false,
            desktop_sound: Source::On,
            microphone: Source::Off,
            thread: Some("t-1".into()),
            camera: Source::Off,
        };
        for state in [running, State::Saving, State::Idle] {
            happens(&model, Event::Recorder(recorder::Event::State(state)), cx);
        }
        if let Some(end) = end {
            happens(&model, Event::Recorder(end), cx);
        }
        assert!(card(&model, cx).is_none(), "{said:?}: a card shows");
        assert!(model.read_with(cx, |m, _| m.recording.waiting.is_none()), "{said:?}");
        assert!(wanted.lock().unwrap().is_empty(), "{said:?}: its file is asked for");
        let notice = model.read_with(cx, |m, _| m.screenshot_notice);
        assert_eq!(notice.is_some(), said.is_some());
        if let (Some(notice), Some(said)) = (notice, said) {
            let mut win = VisualTestContext::from_window(notice, cx);
            win.simulate_resize(size(px(384.), px(72.)));
            win.run_until_parked();
            says(&mut win, said);
        }
    }
}
