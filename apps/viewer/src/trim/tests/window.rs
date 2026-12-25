// SPDX-License-Identifier: MIT
//! Trim in a window, with the player that ships.

use super::{
    footage::{self, PLAIN},
    safety::writer,
    saving::names,
    *,
};
use crate::{
    Location, init,
    media_view::tests::{hear_of, in_player_session},
};
use crowbar_ui::TreeReport;
use gpui::{
    Modifiers, MouseButton, Pixels, Role, TestAppContext, VisualTestContext,
    accesskit::{Action, ActionData, ActionRequest, TreeId},
    point, px, size,
};
use std::path::{Path, PathBuf};

type Win<'a> = &'a mut VisualTestContext;
type View = gpui::Entity<Viewer>;

const SECONDS: f64 = 5.;

struct Room {
    _dir: tempfile::TempDir,
    videos: PathBuf,
    path: PathBuf,
}

impl Room {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let videos = dir.path().join("videos");
        std::fs::create_dir(&videos).unwrap();
        let path = footage::make(&videos, PLAIN, ("320x180", 60, SECONDS), (1., 4.));
        Self {
            videos,
            path,
            _dir: dir,
        }
    }
}

fn open<'a>(cx: &'a mut TestAppContext, path: &Path) -> (View, Win<'a>) {
    cx.executor().allow_parking();
    cx.update(init);
    let path = path.to_owned();
    let (view, win) = cx.add_window_view(|w, cx| {
        let mut viewer = Viewer::new(None, w, cx);
        viewer.open_at(vec![path], Location::Trim, cx);
        viewer
    });
    settled(&view, win);
    (view, win)
}

fn until(view: &View, win: Win, what: &str, ready: impl Fn(&Viewer) -> bool) {
    let began = Instant::now();
    loop {
        win.run_until_parked();
        win.executor().advance_clock(TICK);
        win.run_until_parked();
        if win.update(|_, cx| ready(view.read(cx))) {
            return;
        }
        assert!(began.elapsed() < Duration::from_secs(20), "waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settled(view: &View, win: Win) {
    until(view, win, "the handles", |view| {
        view.trim
            .as_ref()
            .is_some_and(|trim| trim.range.is_known() && trim.range.is_settled() && !trim.reading)
    });
}

/// The number that the picture on show says.
fn shown(view: &Viewer) -> Option<u32> {
    let Some(Document::Media(media)) = &view.document else {
        return None;
    };
    let image = media.image()?;
    let (width, height) = (image.size(0).width.0 as usize, image.size(0).height.0 as usize);
    let bytes = image.as_bytes(0)?;
    Some(
        (0..10)
            .map(|bit| {
                let at = (height / 4 * width + (2 * bit + 1) * width / 20) * 4;
                u32::from(bytes[at] > 110) << bit
            })
            .sum(),
    )
}

fn shows(view: &View, win: Win, frame: u32) {
    until(view, win, &format!("frame {frame}"), |view| shown(view) == Some(frame));
}

fn tree(win: Win) -> TreeReport {
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(win);
    let crossings: Vec<_> = tree
        .crossings()
        .iter()
        .map(|(a, b)| (a.name.clone(), b.name.clone()))
        .collect();
    assert!(crossings.is_empty(), "{crossings:?}");
    tree
}

fn focused(win: Win) -> String {
    let tree = tree(win);
    let focus = win.last_a11y_tree_update().unwrap().focus;
    tree.controls
        .iter()
        .find(|control| control.id == focus)
        .map_or_else(String::new, |control| control.name.clone())
}

fn is_editing(view: &View, win: Win) -> bool {
    win.update(|_, cx| view.read(cx).trim.is_some())
}

fn press(win: Win, name: &str) {
    let id = tree(win)
        .find(Role::Button, name)
        .unwrap_or_else(|| panic!("no {name}"))
        .id;
    act(win, id, Action::Click, None);
}

fn act(win: Win, target_node: gpui::accesskit::NodeId, action: Action, data: Option<ActionData>) {
    win.simulate_a11y_action(ActionRequest {
        action,
        data,
        target_node,
        target_tree: TreeId::ROOT,
    });
    win.run_until_parked();
}

#[gpui::test]
fn the_handles_move_by_the_keyboard_and_show_and_say_their_frame(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    assert_eq!(focused(win), "Trim start");
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(10));
        win.run_until_parked();
    }
    assert_eq!(
        win.update(|_, cx| shown(view.read(cx))),
        Some(0),
        "it opens on the frame that has the focus"
    );
    let value = |win: Win, name| tree(win).find(Role::Slider, name).unwrap().value.clone().unwrap();
    assert_eq!(
        (value(win, "Trim start"), value(win, "Trim end")),
        ("0:00.000".into(), "0:04.983".into())
    );
    let report = tree(win);
    for name in ["Trim start", "Trim end", "Playback position"] {
        report.assert_visible(Role::Slider, name);
    }
    for (name, disabled) in [
        ("Play", false),
        ("Cancel", false),
        ("Replace original", true),
        ("Save", true),
    ] {
        assert_eq!(report.assert_visible(Role::Button, name).disabled, disabled, "{name}");
    }
    report.assert_visible(Role::Label, "Keeps 0:05.000");
    for (keys, frame, says) in [
        ("right right right", 3, "0:00.050"),
        ("shift-right", 63, "0:01.050"),
        ("left", 62, "0:01.033"),
        ("shift-right shift-right", 182, "0:03.033"),
        ("home", 0, "0:00.000"),
        ("shift-right right", 61, "0:01.017"),
    ] {
        win.simulate_keystrokes(keys);
        settled(&view, win);
        shows(&view, win, frame);
        assert_eq!(value(win, "Trim start"), says, "{keys}");
    }
    win.simulate_keystrokes("tab");
    assert_eq!(focused(win), "Trim end");
    for (keys, frame, says) in [
        ("left", 298, "0:04.967"),
        ("shift-left shift-left", 178, "0:02.967"),
        ("home", 61, "0:01.017"),
        ("end", 299, "0:04.983"),
        ("shift-left", 239, "0:03.983"),
    ] {
        win.simulate_keystrokes(keys);
        settled(&view, win);
        shows(&view, win, frame);
        assert_eq!(value(win, "Trim end"), says, "{keys}");
    }
    let report = tree(win);
    assert!(!report.assert_visible(Role::Button, "Save").disabled);
    assert!(!report.assert_visible(Role::Button, "Replace original").disabled);
    report.assert_visible(Role::Label, "Keeps 0:02.983");
    let start = tree(win).find(Role::Slider, "Trim start").unwrap().id;
    act(win, start, Action::SetValue, Some(ActionData::NumericValue(2000.)));
    settled(&view, win);
    shows(&view, win, 120);
    act(win, start, Action::Increment, None);
    settled(&view, win);
    shows(&view, win, 121);
    act(win, start, Action::Decrement, None);
    settled(&view, win);
    shows(&view, win, 120);
}

#[gpui::test]
fn the_handles_follow_the_pointer_and_stop_at_each_other(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_resize(size(px(1000.), px(720.)));
    win.run_until_parked();
    let track = win.debug_bounds("Trim track").unwrap();
    let (left, width) = (track.left() + px(24.), track.size.width - px(48.));
    let at = |share: f32| point(left + width * share, track.center().y);
    let frame =
        |view: &View, win: Win, edge| win.update(|_, cx| view.read(cx).trim.as_ref().unwrap().range.frame(edge).start);
    for (name, edge, share, expected) in [
        ("Trim start", Edge::Start, 0.401, 2_000_000),
        ("Trim end", Edge::End, 0.701, 3_500_000),
        ("Trim end", Edge::End, 0.1, 2_000_000),
        ("Trim end", Edge::End, 0.601, 3_000_000),
        ("Trim start", Edge::Start, 0.95, 3_000_000),
    ] {
        let grip = win.debug_bounds(name).unwrap();
        assert!(grip.size.width >= px(24.) && grip.size.height >= px(24.));
        let from = grip.center();
        let off = if edge == Edge::Start { grip.right() } else { grip.left() } - from.x;
        win.simulate_mouse_move(from, None, Modifiers::default());
        win.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        let to = at(share) - point(off, px(0.));
        win.simulate_mouse_move(
            from + (to - from).map(|by| by / 2.),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        win.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        win.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        settled(&view, win);
        let got = frame(&view, win, edge);
        assert_eq!(got, expected, "{name} to {share}");
        assert_eq!(focused(win), name);
        win.simulate_mouse_move(at(0.5), None, Modifiers::default());
        assert_eq!(frame(&view, win, edge), got, "a pointer that let go moves nothing");
    }
}

#[gpui::test]
fn taking_hold_of_a_handle_and_letting_go_changes_nothing(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right right tab shift-left left left");
    settled(&view, win);
    let ends = |view: &View, win: Win| {
        win.update(|_, cx| {
            let range = &view.read(cx).trim.as_ref().unwrap().range;
            (range.frame(Edge::Start).start, range.frame(Edge::End).start)
        })
    };
    let before = ends(&view, win);
    for name in ["Trim end", "Trim start", "Trim end", "Trim end", "Trim start"] {
        let at = win.debug_bounds(name).unwrap().center();
        win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        for by in [0., 0., 40., 0.] {
            win.simulate_mouse_move(
                at + point(px(by), px(0.)),
                Some(MouseButton::Left),
                Modifiers::default(),
            );
            settled(&view, win);
        }
        win.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        settled(&view, win);
        assert_eq!(ends(&view, win), before, "{name}");
    }
}

/// At 480 fps a player's five milliseconds are more than two frames.
#[gpui::test]
fn playing_and_seeking_never_show_a_frame_before_the_first_kept_one(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = odd::uneven(dir.path()).pop().unwrap();
    let numbers = footage::numbers(&path, &[], "");
    let (view, win) = open(cx, &path);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            go(view, Edge::Start, Move::Steps(50), cx);
        });
    });
    settled(&view, win);
    win.simulate_keystrokes("tab left");
    settled(&view, win);
    let first = win.update(|_, cx| view.read(cx).trim.as_ref().unwrap().range.frame(Edge::Start).start);
    for ms in [0, first / 1000, first / 1000 + 1, first / 1000 + 4] {
        win.update(|_, cx| view.update(cx, |view, cx| media_view::control(view, Control::Seek(150), cx)));
        until(&view, win, "the middle", |view| {
            shown(view).is_some_and(|frame| frame > numbers[62])
        });
        win.update(|_, cx| view.update(cx, |view, cx| media_view::control(view, Control::Seek(ms), cx)));
        shows(&view, win, numbers[50]);
        std::thread::sleep(Duration::from_millis(30));
        win.run_until_parked();
        assert_eq!(
            win.update(|_, cx| shown(view.read(cx))),
            Some(numbers[50]),
            "a seek to {ms} ms"
        );
    }
    win.update(|_, cx| view.update(cx, |view, cx| media_view::control(view, Control::SetSpeed(0.25), cx)));
    win.simulate_keystrokes("end space");
    let began = Instant::now();
    let mut seen = Vec::new();
    loop {
        win.run_until_parked();
        let (frame, state) = win.update(|_, cx| {
            let view = view.read(cx);
            let Some(Document::Media(media)) = &view.document else {
                panic!()
            };
            (shown(view), media.state())
        });
        if !state.paused {
            seen.extend(frame);
        } else if state.ended && !seen.is_empty() {
            break;
        }
        assert!(began.elapsed() < Duration::from_secs(15), "{seen:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        seen.iter().all(|frame| *frame >= numbers[50]),
        "{:?}",
        seen.iter().min()
    );
}

#[gpui::test]
fn a_save_that_fails_at_the_end_stays_whatever_was_asked_meanwhile(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    stand_in(
        &view,
        win,
        &room,
        "case \"$*\" in *faststart*) sleep 1; exit 1;; esac; exec /usr/bin/ffmpeg \"$@\"",
    );
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.update(|_, cx| {
        let course = view
            .read(cx)
            .trim
            .as_ref()
            .unwrap()
            .saving
            .as_ref()
            .unwrap()
            .course
            .clone();
        assert!(course.go_through());
    });
    assert!(!win.simulate_close());
    until(&view, win, "the end of it", |view| {
        view.trim.as_ref().is_some_and(|trim| trim.saving.is_none())
    });
    assert_eq!(win.cx.windows().len(), 1, "the window stays to say what failed");
    tree(win).assert_visible(Role::Alert, "Could not write this video as an MP4.");
    assert_eq!(names(&room.videos), ["recording.mp4"]);
}

#[gpui::test]
fn a_reading_of_an_earlier_visit_ends_with_it(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    let earlier = win.update(|_, cx| view.read(cx).trim.as_ref().unwrap().reads.token());
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            go(view, Edge::Start, Move::To(4_900_000), cx);
            assert!(view.trim.as_ref().unwrap().reading, "a reading is on its way");
            leave(view, cx);
            begin(view, cx);
        });
    });
    assert!(earlier.load(std::sync::atomic::Ordering::Acquire), "it is cancelled");
    settled(&view, win);
    win.update(|_, cx| {
        let trim = view.read(cx).trim.as_ref().unwrap();
        assert!(!Arc::ptr_eq(&trim.reads.token(), &earlier));
        assert_eq!((trim.range.frame(Edge::Start).start, trim.error.as_deref()), (0, None));
    });
}

#[gpui::test]
fn trim_says_which_sound_it_leaves_out(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let path = room.videos.join("phone.mp4");
    let [from, to] = [&room.path, &path].map(|path| path.to_str().unwrap());
    footage::ffmpeg([
        "-i",
        from,
        "-map",
        "0:v",
        "-map",
        "0:a",
        "-map",
        "0:a",
        "-c",
        "copy",
        "-movflags",
        "+faststart",
        to,
    ]);
    saving::unknown_sound(&path, &[1]);
    let none = room.videos.join("none.mp4");
    std::fs::copy(&path, &none).unwrap();
    saving::unknown_sound(&none, &[0]);
    let (view, win) = open(cx, &path);
    assert!(
        tree(win)
            .find(Role::Status, "One track of its sound cannot be read and is left out.")
            .is_some()
    );
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            leave(view, cx);
            view.open_at(vec![none.clone()], Location::Trim, cx);
        });
    });
    until(&view, win, "the next video", |view| {
        !view.busy && view.path.as_ref() == Some(&none)
    });
    settled(&view, win);
    let says = "The trimmed video will have no sound, since it cannot be read.";
    assert!(tree(win).find(Role::Status, says).is_some());
}

#[gpui::test]
fn playing_keeps_to_what_is_kept(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right shift-right tab shift-left shift-left shift-left left left");
    settled(&view, win);
    win.simulate_keystrokes("shift-tab");
    let range = |view: &View, win: Win| {
        win.update(|_, cx| {
            let range = &view.read(cx).trim.as_ref().unwrap().range;
            (range.frame(Edge::Start).start / 1000, range.frame(Edge::End).end / 1000)
        })
    };
    assert_eq!(range(&view, win), (2000, 2000 + 16));
    win.simulate_keystrokes("tab shift-right");
    settled(&view, win);
    let (from, to) = range(&view, win);
    assert_eq!((from, to), (2000, 3016));
    for round in 0..2 {
        win.simulate_keystrokes("space");
        until(
            &view,
            win,
            "playback",
            |view| matches!(&view.document, Some(Document::Media(media)) if !media.state().paused && !media.state().ended),
        );
        let began = Instant::now();
        let mut seen = Vec::new();
        loop {
            win.run_until_parked();
            let (at, state) = win.update(|_, cx| {
                let Some(Document::Media(media)) = &view.read(cx).document else {
                    panic!()
                };
                (media.position(), media.state())
            });
            if !state.paused || state.ended {
                seen.push(at);
            }
            if state.ended {
                break;
            }
            assert!(began.elapsed() < Duration::from_secs(10), "{round}: {seen:?}");
            std::thread::sleep(Duration::from_millis(3));
        }
        assert!(!seen.is_empty());
        assert!(
            seen.iter().all(|at| (from - 17..=to + 1).contains(at)),
            "{round}: {from} to {to}: {seen:?}"
        );
        shows(&view, win, 180);
        std::thread::sleep(Duration::from_millis(30));
        win.run_until_parked();
        assert_eq!(
            win.update(|_, cx| shown(view.read(cx))),
            Some(180),
            "it ends on the last frame that is kept"
        );
    }
    let slider = tree(win).find(Role::Slider, "Playback position").unwrap().id;
    for keys in [
        "home",
        "end",
        "left left left",
        "right right right",
        ". . .",
        "home , ,",
    ] {
        act(win, slider, Action::Focus, None);
        win.simulate_keystrokes(keys);
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(10));
            win.run_until_parked();
        }
        let at = win.update(|_, cx| match &view.read(cx).document {
            Some(Document::Media(media)) => media.position(),
            _ => panic!(),
        });
        assert!((2000..=3017).contains(&at), "{keys}: {at}");
        let frame = win.update(|_, cx| shown(view.read(cx)));
        assert!(
            frame.is_some_and(|frame| (120..=180).contains(&frame)),
            "{keys}: {frame:?}"
        );
    }
}

/// Word of where the player was before the start moved can come after the next command.
#[gpui::test]
fn late_word_of_an_earlier_place_does_not_undo_what_was_asked_since(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right shift-right");
    settled(&view, win);
    shows(&view, win, 120);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            media_view::control(view, Control::Seek(3000), cx);
            let Some(Document::Media(media)) = &mut view.document else {
                panic!()
            };
            hear_of(media, 0);
        });
    });
    shows(&view, win, 180);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            media_view::control(view, Control::FrameStep(false), cx);
            media_view::control(view, Control::FrameStep(false), cx);
            media_view::control(view, Control::FrameStep(true), cx);
            let Some(Document::Media(media)) = &mut view.document else {
                panic!()
            };
            hear_of(media, 1900);
        });
    });
    shows(&view, win, 120);
}

/// Playing can be asked for before the player tells that it is where it was sent.
#[gpui::test]
fn playing_goes_on_from_the_place_that_was_asked_for(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right shift-right tab shift-left");
    settled(&view, win);
    let seek = |view: &mut Viewer, ms, cx: &mut Context<Viewer>| media_view::control(view, Control::Seek(ms), cx);
    let play = |view: &mut Viewer, cx: &mut Context<Viewer>| media_view::control(view, Control::Pause(false), cx);
    let stops = |view: &View, win: Win| {
        until(
            view,
            win,
            "the end",
            |view| matches!(&view.document, Some(Document::Media(media)) if media.state().ended && media.state().paused),
        );
    };
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            media_view::control(view, Control::SetSpeed(0.5), cx);
            seek(view, 2500, cx);
        });
    });
    shows(&view, win, 150);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            seek(view, 5000, cx);
            play(view, cx);
        });
    });
    until(&view, win, "it to play from the start", |view| {
        shown(view).is_some_and(|frame| (120..150).contains(&frame))
    });
    stops(&view, win);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            seek(view, 3000, cx);
            play(view, cx);
        });
    });
    until(&view, win, "it to play from the middle", |view| {
        let frame = shown(view);
        assert!(!frame.is_some_and(|frame| frame < 180), "{frame:?}");
        frame.is_some_and(|frame| (181..230).contains(&frame))
    });
    win.update(|_, cx| view.update(cx, |view, cx| seek(view, 3800, cx)));
    stops(&view, win);
    win.update(|_, cx| view.update(cx, |view, cx| play(view, cx)));
    until(&view, win, "it to play from the start again", |view| {
        shown(view).is_some_and(|frame| (120..150).contains(&frame))
    });
}

/// The picture is drawn whole: inside its place, and as large as fits there.
#[gpui::test]
fn the_whole_picture_is_shown_whatever_its_shape(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let paths: Vec<_> = ["640x480", "640x360", "360x640", "1280x200"]
        .into_iter()
        .map(|shape| {
            let path = room.videos.join(format!("{shape}.mp4"));
            let picture = format!("testsrc2=s={shape}:r=30:d=1");
            footage::ffmpeg([
                "-f",
                "lavfi",
                "-i",
                &picture,
                "-pix_fmt",
                "yuv420p",
                path.to_str().unwrap(),
            ]);
            path
        })
        .collect();
    let (view, win) = open(cx, &paths[0]);
    for path in &paths {
        win.update(|_, cx| {
            view.update(cx, |view, cx| {
                leave(view, cx);
                view.open_at(vec![path.clone()], Location::Trim, cx);
            });
        });
        until(&view, win, "the next video", |view| {
            !view.busy && view.path.as_ref() == Some(path)
        });
        settled(&view, win);
        for (width, height) in [(720., 480.), (1000., 720.)] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let place = win.debug_bounds("Trim picture").unwrap();
            let image = win.debug_bounds("Trim image").unwrap();
            let pixels = win.update(|_, cx| match &view.read(cx).document {
                Some(Document::Media(media)) => media.image().unwrap().size(0),
                _ => panic!(),
            });
            let drawn = gpui::ObjectFit::Contain.get_bounds(image, pixels);
            let near = |a: Pixels, b: Pixels| (a - b).abs() < px(1.5);
            assert!(
                drawn.left() > place.left() - px(1.)
                    && drawn.top() > place.top() - px(1.)
                    && drawn.right() < place.right() + px(1.)
                    && drawn.bottom() < place.bottom() + px(1.),
                "{path:?} at {width}: {drawn:?} in {place:?}"
            );
            assert!(near(drawn.size.width, place.size.width) || near(drawn.size.height, place.size.height));
            let shape = f32::from(drawn.size.width) / f32::from(drawn.size.height);
            assert!((shape / (pixels.width.0 as f32 / pixels.height.0 as f32) - 1.).abs() < 0.02);
            assert!(place.bottom() <= win.debug_bounds("Trim track").unwrap().top());
        }
    }
}

#[gpui::test]
fn the_picture_is_the_frame_a_handle_stands_on_in_every_kind_of_video(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut paths = odd::uneven(dir.path());
    paths.extend(odd::others(dir.path()));
    let (view, win) = open(cx, &paths[0]);
    for path in &paths {
        win.update(|_, cx| {
            view.update(cx, |view, cx| {
                leave(view, cx);
                view.open_at(vec![path.clone()], Location::Trim, cx);
            });
        });
        until(&view, win, "the next video", |view| {
            !view.busy && view.path.as_ref() == Some(path)
        });
        settled(&view, win);
        let numbers = footage::numbers(path, &[], "");
        let frames = saving::frames(
            &crate::media_worker::Source::open(path, &std::sync::atomic::AtomicBool::new(false)).unwrap(),
        );
        assert_eq!(numbers.len(), frames.len(), "{path:?}");
        let last = frames.len() - 1;
        until(&view, win, &format!("the first frame of {path:?}"), |view| {
            shown(view) == Some(numbers[0])
        });
        for index in [1, 2, 3, 4, last / 3, last / 2, last - 1, last, 0] {
            win.update(|_, cx| view.update(cx, |view, cx| go(view, Edge::Start, Move::To(frames[index].start), cx)));
            settled(&view, win);
            until(
                &view,
                win,
                &format!("frame {index} of {path:?}, {}", numbers[index]),
                |view| shown(view) == Some(numbers[index]),
            );
            std::thread::sleep(Duration::from_millis(20));
            win.run_until_parked();
            assert_eq!(
                win.update(|_, cx| shown(view.read(cx))),
                Some(numbers[index]),
                "{index} of {path:?}"
            );
        }
    }
}

/// Every player leaves out what the file hides, and counts from what it shows.
#[gpui::test]
fn a_video_opens_on_its_first_frame_that_is_not_hidden(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    cx.executor().allow_parking();
    cx.update(init);
    for path in &odd::uneven(dir.path())[..2] {
        let (view, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        until(&view, win, "the picture", |view| shown(view).is_some());
        let first = win.update(|_, cx| {
            let view = view.read(cx);
            let Some(Document::Media(media)) = &view.document else {
                panic!()
            };
            (shown(view), media.state().position)
        });
        assert_eq!(first, (Some(footage::numbers(path, &[], "")[0]), Some(0.)), "{path:?}");
    }
}

#[gpui::test]
fn the_end_can_be_marked_again_after_playing_to_it(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right shift-right shift-right tab shift-left");
    settled(&view, win);
    let end =
        |view: &View, win: Win| win.update(|_, cx| view.read(cx).trim.as_ref().unwrap().range.frame(Edge::End).start);
    let chosen = end(&view, win);
    win.simulate_keystrokes("space");
    until(
        &view,
        win,
        "the end",
        |view| matches!(&view.document, Some(Document::Media(media)) if media.state().ended),
    );
    win.simulate_keystrokes("o");
    settled(&view, win);
    assert_eq!(end(&view, win), chosen);
}

#[gpui::test]
fn looping_comes_back_after_trim(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    let loops = |view: &View, win: Win| {
        win.update(|_, cx| matches!(&view.read(cx).document, Some(Document::Media(media)) if media.loops()))
    };
    for looped in [false, true] {
        assert!(!loops(&view, win), "nothing loops in Trim");
        win.simulate_keystrokes("escape");
        assert!(!is_editing(&view, win));
        assert_eq!(loops(&view, win), looped);
        if !looped {
            win.simulate_keystrokes("r ctrl-shift-t");
            settled(&view, win);
        }
    }
}

#[gpui::test]
fn a_first_reading_that_fails_gives_the_keyboard_back(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    until(
        &view,
        win,
        "the stills",
        |view| matches!(&view.document, Some(Document::Media(media)) if !media.strip().is_empty()),
    );
    win.simulate_keystrokes("escape");
    std::fs::File::options()
        .write(true)
        .open(&room.path)
        .unwrap()
        .set_len(20)
        .unwrap();
    win.simulate_keystrokes("ctrl-shift-t");
    win.run_until_parked();
    assert!(!is_editing(&view, win));
    win.update(|w, cx| {
        let view = view.read(cx);
        assert!(view.status.contains("Could not trim"), "{}", view.status);
        assert!(view.focus.is_focused(w));
    });
}

#[gpui::test]
fn a_question_keeps_the_keyboard_and_the_video_still(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    let track = tree(win).find(Role::Slider, "Playback position").unwrap().id;
    let still = |view: &View, win: Win| {
        assert!(tree(win).find(Role::Slider, "Playback position").unwrap().disabled);
        act(win, track, Action::SetValue, Some(ActionData::NumericValue(3000.)));
        std::thread::sleep(Duration::from_millis(100));
        win.run_until_parked();
        assert!(
            win.update(|_, cx| holds(view.read(cx))),
            "the desktop's media keys are left out"
        );
        assert_eq!(win.update(|_, cx| shown(view.read(cx))), Some(60));
    };
    shows(&view, win, 60);
    win.simulate_keystrokes("escape");
    still(&view, win);
    for name in ["Discard trim", "Keep editing", "Discard trim"] {
        win.simulate_keystrokes("tab");
        assert_eq!(focused(win), name);
    }
    win.simulate_keystrokes("shift-tab");
    assert_eq!(focused(win), "Keep editing");
    win.simulate_keystrokes("enter");
    stand_in(
        &view,
        win,
        &room,
        "case \"$*\" in *faststart*) exec sleep 60;; esac; exec /usr/bin/ffmpeg \"$@\"",
    );
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    win.simulate_keystrokes("right home");
    still(&view, win);
}

/// Once a save goes through there is no Cancel to press, and closing waits for its end.
#[gpui::test]
fn cancel_goes_away_when_it_no_longer_cancels(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    let go = room.videos.parent().unwrap().join("go");
    let script = format!(
        "case \"$*\" in *faststart*) while ! [ -e '{}' ]; do sleep 0.05; done;; esac; exec /usr/bin/ffmpeg \"$@\"",
        go.display()
    );
    stand_in(&view, win, &room, &script);
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert!(!win.simulate_close());
    assert_eq!(focused(win), "Keep saving");
    win.update(|_, cx| {
        let course = view
            .read(cx)
            .trim
            .as_ref()
            .unwrap()
            .saving
            .as_ref()
            .unwrap()
            .course
            .clone();
        assert!(course.go_through());
    });
    win.executor().advance_clock(TICK);
    win.run_until_parked();
    let report = tree(win);
    for name in ["Cancel", "Keep saving", "Stop & close"] {
        assert!(report.find(Role::Button, name).is_none(), "{name}");
    }
    let bar = report.assert_visible(Role::ProgressIndicator, "Saving the trimmed video");
    assert_eq!(bar.value.as_deref(), Some("Putting the new file in place…"));
    win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
    assert!(!win.simulate_close());
    assert!(
        tree(win).find(Role::Button, "Keep saving").is_none(),
        "there is nothing left to ask"
    );
    std::fs::write(&go, b"").unwrap();
    let began = Instant::now();
    while !win.cx.windows().is_empty() {
        win.run_until_parked();
        assert!(began.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(names(&room.videos), ["recording-trimmed.mp4", "recording.mp4"]);
}

#[gpui::test]
fn the_frame_that_plays_can_become_either_end(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.update(|_, cx| view.update(cx, |view, cx| media_view::control(view, Control::Seek(1500), cx)));
    shows(&view, win, 90);
    win.simulate_keystrokes("i");
    settled(&view, win);
    win.update(|_, cx| view.update(cx, |view, cx| media_view::control(view, Control::Seek(4000), cx)));
    shows(&view, win, 240);
    win.simulate_keystrokes("o");
    settled(&view, win);
    win.update(|_, cx| {
        let range = &view.read(cx).trim.as_ref().unwrap().range;
        assert_eq!(
            (range.frame(Edge::Start).start, range.frame(Edge::End).start),
            (1_500_000, 4_000_000)
        );
    });
}

#[gpui::test]
fn saving_puts_the_trimmed_video_beside_the_original_and_returns_to_it(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right tab shift-left");
    settled(&view, win);
    win.update(|_, cx| {
        view.update(cx, |view, cx| {
            go(view, Edge::Start, Move::To(3_000_000), cx);
            assert!(
                !view.trim.as_ref().unwrap().may_save(),
                "the frame there is not read yet"
            );
            go(view, Edge::Start, Move::To(1_000_000), cx);
        });
    });
    settled(&view, win);
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert_eq!(focused(win), "Cancel");
    let report = tree(win);
    report.assert_visible(Role::ProgressIndicator, "Saving the trimmed video");
    assert!(report.find(Role::Slider, "Trim start").unwrap().disabled);
    until(&view, win, "the save", |view| view.trim.is_none());
    let new = room.videos.join("recording-trimmed.mp4");
    assert_eq!(names(&room.videos), ["recording-trimmed.mp4", "recording.mp4"]);
    assert_eq!(footage::numbers(&new, &[], ""), (60..=239).collect::<Vec<_>>());
    win.update(|w, cx| {
        let view = view.read(cx);
        assert_eq!(view.path.as_ref(), Some(&room.path));
        assert_eq!(view.status, "Saved as recording-trimmed.mp4");
        assert!(view.focus.is_focused(w));
        assert!(view.can_change_file());
    });
    win.simulate_keystrokes("end space");
    until(&view, win, "the whole video", |view| {
        shown(view).is_some_and(|frame| frame > 290)
    });
}

#[gpui::test]
fn replacing_opens_the_new_file_under_the_old_name(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    let trash = view.read_with(win, |view, _| view.trash_folder().unwrap());
    win.simulate_keystrokes("shift-right shift-right");
    settled(&view, win);
    press(win, "Replace original");
    until(&view, win, "the new file", |view| {
        view.trim.is_none()
            && !view.busy
            && matches!(&view.document, Some(Document::Media(media)) if media.source().info.length() < 3_100_000)
    });
    shows(&view, win, 120);
    assert_eq!(names(&room.videos), ["recording.mp4"]);
    assert_eq!(names(&trash.join("files")), ["recording.mp4"]);
    win.update(|w, cx| {
        let view = view.read(cx);
        assert_eq!(view.path.as_ref(), Some(&room.path));
        assert_eq!(view.status, "Replaced. The original is in the Trash.");
        assert!(view.focus.is_focused(w));
    });
}

fn stand_in(view: &View, win: Win, room: &Room, script: &str) {
    let writer = writer(room.videos.parent().unwrap(), script);
    win.update(|_, cx| view.update(cx, |view, _| view.trim.as_mut().unwrap().writer = writer));
}

#[gpui::test]
fn a_save_that_is_stopped_or_fails_keeps_the_trim_and_its_place(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right shift-right");
    settled(&view, win);
    for (button, script, says) in [
        (
            "Save",
            "case \"$*\" in *faststart*) echo out_time_us=900000 > progress; exec sleep 60;; esac; exec /usr/bin/ffmpeg \"$@\"",
            "Saving stopped. Nothing was saved.",
        ),
        (
            "Replace original",
            "exec sleep 60",
            "Saving stopped. Nothing was saved.",
        ),
        ("Save", "exit 1", "Could not write this video as an MP4."),
    ] {
        stand_in(&view, win, &room, script);
        press(win, button);
        if script != "exit 1" {
            assert_eq!(focused(win), "Cancel");
            if script.contains("900000") {
                until(&view, win, "progress", |view| {
                    view.trim
                        .as_ref()
                        .unwrap()
                        .saving
                        .as_ref()
                        .is_some_and(|saving| saving.course.written() == 900_000)
                });
                win.executor().advance_clock(TICK);
                let bar = tree(win)
                    .assert_visible(Role::ProgressIndicator, "Saving the trimmed video")
                    .clone();
                assert_eq!(bar.numeric_value, Some(30.));
                assert!(bar.value.unwrap().starts_with("Saving… 30%"));
            }
            win.simulate_keystrokes("enter");
        }
        until(&view, win, "the end of it", |view| {
            view.trim.as_ref().unwrap().saving.is_none()
        });
        tree(win).assert_visible(Role::Alert, says);
        assert_eq!(focused(win), button);
        assert_eq!(names(&room.videos), ["recording.mp4"]);
        win.update(|_, cx| {
            assert_eq!(
                view.read(cx).trim.as_ref().unwrap().range.frame(Edge::Start).start,
                2_000_000
            );
        });
    }
}

#[gpui::test]
fn leaving_with_a_trim_that_is_not_saved_asks_first(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("escape");
    assert!(!is_editing(&view, win), "nothing was cut, so nothing is asked");
    win.simulate_keystrokes("ctrl-shift-t");
    settled(&view, win);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    for (key, asks, goes) in [
        ("escape", "Discard this trim?", "Discard trim"),
        ("ctrl-q", "Discard this trim and close?", "Discard & close"),
        ("ctrl-o", "Discard this trim and open another file?", "Discard & open"),
    ] {
        win.simulate_keystrokes(key);
        let report = tree(win);
        report.assert_visible(Role::AlertDialog, asks);
        report.assert_visible(Role::Button, "Keep editing");
        report.assert_visible(Role::Button, goes);
        assert_eq!(focused(win), "Keep editing");
        win.simulate_keystrokes("right i shift-left ctrl-s");
        win.simulate_keystrokes("escape");
        assert_eq!(focused(win), "Trim start");
        win.update(|_, cx| {
            assert_eq!(
                view.read(cx).trim.as_ref().unwrap().range.frame(Edge::Start).start,
                1_000_000
            );
        });
        assert!(!win.did_prompt_for_paths());
    }
    assert!(!win.simulate_close(), "a close from outside asks too");
    win.simulate_keystrokes("enter");
    win.simulate_keystrokes("alt-right delete ctrl-m ctrl-z");
    assert!(is_editing(&view, win) && names(&room.videos) == ["recording.mp4"]);
    win.simulate_keystrokes("ctrl-o tab enter");
    win.run_until_parked();
    assert!(!is_editing(&view, win) && win.did_prompt_for_paths());
}

#[gpui::test]
fn closing_during_a_save_asks_and_stops_it_before_the_window_goes(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    stand_in(&view, win, &room, "head -c 300000 /dev/zero; exec sleep 60");
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert!(!win.simulate_close());
    tree(win).assert_visible(Role::AlertDialog, "Stop saving this trim and close?");
    win.simulate_keystrokes("escape");
    assert_eq!(focused(win), "Cancel");
    assert!(!win.simulate_close());
    win.simulate_keystrokes("tab enter");
    let began = Instant::now();
    while !win.cx.windows().is_empty() {
        win.run_until_parked();
        assert!(began.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(names(&room.videos), ["recording.mp4"]);
}

#[gpui::test]
fn every_control_is_whole_in_the_smallest_window(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::typography::TextSize;
    if !in_player_session() {
        return;
    }
    let room = Room::new();
    let (view, win) = open(cx, &room.path);
    win.simulate_keystrokes("shift-right");
    settled(&view, win);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (width, height) in [(720_f32, 480_f32), (1000., 720.)] {
        win.simulate_resize(size(px(width), px(height)));
        for text in [11, 13, 20] {
            let chosen = crowbar_ui::UiPalette::default().with_text_size(TextSize::new(text).unwrap());
            view.update(win, |viewer, cx| {
                crowbar_ui::sync_component_theme(chosen, cx);
                viewer.set_palette(chosen, cx);
            });
            let long = "You cannot save in this video's folder. Copy the video to another folder and trim it there.";
            for (asking, error) in [(false, None), (false, Some(long)), (true, None)] {
                view.update(win, |viewer, cx| {
                    viewer.trim.as_mut().unwrap().error = error.map(str::to_owned);
                    cx.notify();
                });
                if asking {
                    win.simulate_keystrokes("ctrl-o");
                }
                let report = tree(win);
                for control in report.controls.iter().filter(|control| !control.hidden) {
                    if let Some(b) = control.bounds {
                        let inside = b.x0 >= 0.
                            && b.y0 >= 0.
                            && b.x1 <= f64::from(width) * scale
                            && b.y1 <= f64::from(height) * scale;
                        assert!(inside, "{width}x{height} at {text}: {} {b:?}", control.name);
                    }
                }
                assert_eq!(win.debug_bounds("Trim status").is_some(), error.is_some());
                let picture = win.debug_bounds("Trim picture").unwrap();
                assert!(picture.size.height > px(height / 3.), "{picture:?}");
                if asking {
                    win.simulate_keystrokes("escape");
                }
            }
        }
    }
}

#[gpui::test]
fn trim_is_offered_for_a_video_alone_and_says_what_it_leaves_out(cx: &mut TestAppContext) {
    if !in_player_session() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let film = crate::media::tests::fixture(dir.path(), "mp4");
    let song = crate::media::tests::fixture(dir.path(), "wav");
    let old = dir.path().join("old.avi");
    footage::ffmpeg([
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=96x64:r=10:d=3",
        "-c:v",
        "mpeg4",
        "-bf",
        "2",
        old.to_str().unwrap(),
    ]);
    let (view, win) = open(cx, &film);
    assert!(
        tree(win)
            .find(Role::Status, "The trimmed video will have no chapters.")
            .is_some()
    );
    win.simulate_keystrokes("escape");
    assert!(!tree(win).find(Role::Button, "Trim").unwrap().disabled);
    win.update(|_, cx| view.update(cx, |view, cx| view.open_at(vec![song.clone()], Location::Start, cx)));
    until(&view, win, "the song", |view| {
        !view.busy && view.path.as_ref() == Some(&song)
    });
    assert!(tree(win).find(Role::Button, "Trim").is_none());
    win.simulate_keystrokes("ctrl-shift-t");
    assert!(!is_editing(&view, win));
    win.update(|_, cx| assert_eq!(view.read(cx).status, "Choose a video to trim."));
    win.update(|_, cx| view.update(cx, |view, cx| view.open_at(vec![old.clone()], Location::Start, cx)));
    until(&view, win, "the old video", |view| {
        !view.busy && view.path.as_ref() == Some(&old)
    });
    assert!(tree(win).find(Role::Button, "Trim").unwrap().disabled);
    win.simulate_keystrokes("ctrl-shift-t");
    assert!(!is_editing(&view, win));
    win.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.status.contains("cannot be cut exactly"), "{}", view.status);
        assert_eq!(offer(view).unwrap().why_not, Some(view.status.as_str()));
    });
}
