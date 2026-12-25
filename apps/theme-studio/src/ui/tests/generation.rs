// SPDX-License-Identifier: MIT

use super::{Desk, Studio, click, keys, pick, read, resize, says, tree, typed};
use crate::ui::{Page, library::RowId};
use crowbar_actions::appearance::{
    current_trial,
    library::{PICTURE_LIMIT, artwork_fixture as fixture},
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(30);

struct Lever {
    desk: Desk,
    listener: UnixListener,
    reference: PathBuf,
}

impl Lever {
    fn new() -> Self {
        let mut desk = Desk::new();
        let listener = fixture::bind(&mut desk.paths, desk.dir.path().join("lever")).unwrap();
        let reference = desk.picture("Coastal colors.png", [25, 146, 184]);
        Self {
            desk,
            listener,
            reference,
        }
    }

    fn check(&self, cx: &mut VisualTestContext, status: &Value, joins: bool) {
        thread::scope(|scope| {
            scope.spawn(|| drop(fixture::status(&self.listener, status).unwrap()));
            click(cx, Role::Button, if joins { "Add a wallpaper" } else { "New theme" });
            click(cx, Role::MenuItem, "Generate with Agent…");
        });
    }

    fn serve(&self, status: &Value) -> thread::JoinHandle<Value> {
        let status = status.clone();
        let listener = self.listener.try_clone().unwrap();
        let bytes = fs::read(&self.reference).unwrap();
        thread::spawn(move || {
            let mut peer = fixture::status(&listener, &status).unwrap();
            let until = Instant::now() + WAIT;
            let request = peer.read_frame_before::<Value>(until).unwrap();
            let image = fixture::generated(&request, &bytes, 32, 18).unwrap();
            peer.write_frame_before(&image, until).unwrap();
            request
        })
    }

    fn untouched(&self) {
        self.desk.untouched();
        assert!(current_trial(&self.desk.paths).unwrap().is_none());
    }
}

async fn settled(studio: &Entity<Studio>, cx: &mut VisualTestContext) {
    cx.condition(studio, |s, _| s.page.is_none() && !s.busy).await;
    cx.run_until_parked();
}

#[gpui::test]
async fn the_destination_is_named_before_anything_is_sent_and_the_picture_starts_a_new_theme(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (status, named, backend) in [
        (
            fixture::provider(),
            "Provider Studio Images (studio) · Model coast-1 · https://example.org",
            "provider",
        ),
        (
            fixture::harness(),
            "Harness Work (work) · Model gemini-4-neon",
            "harness",
        ),
    ] {
        let lever = Lever::new();
        let (studio, cx) = lever.desk.open(cx);
        lever.check(cx, &status, false);
        says(cx, named);
        assert!(tree(cx).assert_visible(Role::Button, "Generate").disabled);
        typed(cx, "Wind over sand");
        let reference = backend == "provider";
        if reference {
            click(cx, Role::Button, "Add a reference picture…");
            pick(cx, Some(&lever.reference));
            says(cx, "Coastal colors.png");
        }
        let peer = lever.serve(&status);
        click(cx, Role::Button, "Generate");
        let request = peer.join().unwrap();
        assert_eq!(request["prompt"], "Wind over sand");
        assert_eq!(request["backend"], backend);
        assert_eq!(request.get("reference_images").is_some(), reference);
        settled(&studio, cx).await;
        read(&studio, cx, |s| {
            let theme = s.theme().unwrap();
            assert!(theme.id().is_none() && s.dirty());
            assert_eq!((theme.accent_sample().rgb(), theme.pictures().len()), (0x1992b8, 1));
        });
        lever.untouched();
    }
}

#[gpui::test]
async fn a_generated_wallpaper_joins_the_open_theme_and_keeps_its_edits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let lever = Lever::new();
    let (studio, cx) = lever.desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Cove");
    keys(cx, "ctrl-2");
    let colors = read(&studio, cx, |s| s.theme().unwrap().colors());
    let status = fixture::provider();
    lever.check(cx, &status, true);
    typed(cx, "Sea foam");
    let peer = lever.serve(&status);
    keys(cx, "enter");
    assert_eq!(peer.join().unwrap()["prompt"], "Sea foam");
    settled(&studio, cx).await;
    read(&studio, cx, |s| {
        let theme = s.theme().unwrap();
        assert_eq!((theme.name.as_str(), theme.pictures().len()), ("Cove", 1));
        assert_eq!(theme.colors(), colors);
    });
    lever.untouched();
    keys(cx, "ctrl-z");
    read(&studio, cx, |s| assert!(s.theme().unwrap().pictures().is_empty()));
}

#[gpui::test]
async fn cancelling_stops_the_run_and_a_late_picture_is_dropped(cx: &mut TestAppContext) {
    stop(cx, false).await;
}

#[gpui::test]
async fn closing_the_window_waits_until_the_run_has_stopped(cx: &mut TestAppContext) {
    stop(cx, true).await;
}

async fn stop(cx: &mut TestAppContext, close: bool) {
    cx.executor().allow_parking();
    {
        let lever = Lever::new();
        let (studio, cx) = lever.desk.open(cx);
        let status = fixture::provider();
        lever.check(cx, &status, false);
        typed(cx, "Dunes");
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let lever = &lever;
            let server = scope.spawn(move || {
                let mut peer = fixture::status(&lever.listener, &status).unwrap();
                let until = Instant::now() + WAIT;
                let request = peer.read_frame_before::<Value>(until).unwrap();
                let late = fixture::generated(&request, &fs::read(&lever.reference).unwrap(), 32, 18).unwrap();
                tx.send(()).unwrap();
                let cancel = peer.read_frame_before::<Value>(until).unwrap();
                assert_eq!(
                    cancel,
                    json!({"op":"cancel-capability","request_id":request["request_id"]})
                );
                let _ = peer.write_frame_before(&late, until);
            });
            keys(cx, "enter");
            rx.recv_timeout(WAIT).unwrap();
            let shown = tree(cx);
            shown.assert_visible(Role::Button, "Cancel");
            assert!(shown.find(Role::Button, "Generate").is_none());
            keys(cx, "ctrl-s ctrl-o ctrl-n");
            assert!(!cx.did_prompt_for_paths());
            keys(cx, if close { "ctrl-q" } else { "escape" });
            server.join().unwrap();
        });
        if close {
            cx.condition(&studio, |s, _| s.page.is_none()).await;
            cx.run_until_parked();
            assert!(cx.read(|cx| cx.windows().is_empty()));
        } else {
            settled(&studio, cx).await;
            read(&studio, cx, |s| {
                assert!(s.message.contains("Cancelled"));
                assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
            });
        }
        lever.untouched();
    }
}

#[gpui::test]
fn a_missing_choice_of_model_says_where_to_make_it(cx: &mut TestAppContext) {
    for (state, reason) in [
        ("ambiguous", "Choose one in Lever Settings"),
        ("unavailable", "Set it up in Lever Settings"),
        ("off", "Turn it on in Lever Settings"),
    ] {
        let lever = Lever::new();
        let (studio, cx) = lever.desk.open(cx);
        lever.check(cx, &fixture::inactive(state), true);
        says(cx, reason);
        let shown = tree(cx);
        assert!(shown.find(Role::Button, "Generate").is_none());
        assert!(shown.assert_visible(Role::Button, "Check again").focused);
        keys(cx, "escape");
        read(&studio, cx, |s| assert!(s.page.is_none()));
        lever.untouched();
    }
}

#[gpui::test]
async fn a_failure_keeps_the_words_and_a_changed_destination_receives_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let lever = Lever::new();
    let (studio, cx) = lever.desk.open(cx);
    lever.check(cx, &fixture::provider(), false);
    typed(cx, "Silver clouds");
    for changed in [false, true] {
        thread::scope(|scope| {
            scope.spawn(|| {
                let status = if changed {
                    fixture::harness()
                } else {
                    fixture::provider()
                };
                let mut peer = fixture::status(&lever.listener, &status).unwrap();
                let until = Instant::now() + WAIT;
                if changed {
                    assert!(peer.read_frame_before::<Value>(until).is_err());
                } else {
                    let request = peer.read_frame_before::<Value>(until).unwrap();
                    assert_eq!(request["prompt"], "Silver clouds");
                    let error = json!({"reply":"error","code":"error","message":"hidden details"});
                    peer.write_frame_before(&error, until).unwrap();
                }
            });
            click(cx, Role::Button, "Generate");
        });
        cx.condition(
            &studio,
            |s, _| matches!(&s.page, Some(Page::Generation(page)) if !page.running()),
        )
        .await;
        cx.run_until_parked();
        if changed {
            says(cx, "The image generator is not the one you were shown.");
        } else {
            says(
                cx,
                "No picture came back. Check the network and your description, then try again.",
            );
            let field = tree(cx)
                .assert_visible(Role::TextInput, "Describe the wallpaper")
                .clone();
            assert_eq!(field.value.as_deref(), Some("Silver clouds"));
        }
    }
    thread::scope(|scope| {
        scope.spawn(|| drop(fixture::status(&lever.listener, &fixture::harness()).unwrap()));
        click(cx, Role::Button, "Check again");
    });
    says(cx, "Harness Work (work) · Model gemini-4-neon");
    let field = tree(cx)
        .assert_visible(Role::TextInput, "Describe the wallpaper")
        .clone();
    assert_eq!(field.value.as_deref(), Some("Silver clouds"));
    lever.untouched();
}

#[gpui::test]
fn a_full_theme_takes_no_more_wallpapers_and_a_small_window_shows_who_receives_the_words(cx: &mut TestAppContext) {
    let lever = Lever::new();
    let pictures: Vec<_> = (0..PICTURE_LIMIT)
        .map(|index| {
            lever
                .desk
                .picture(&format!("Picture-{index}.png"), [index as u8, 146, 184])
        })
        .collect();
    lever.desk.save("Collection", &pictures);
    let (studio, cx) = lever.desk.open(cx);
    super::press(&studio, cx, super::Key::Row(RowId::Theme("collection".into())));
    click(cx, Role::Button, "Add a wallpaper");
    let shown = tree(cx);
    for name in ["Choose image…", "From your wallpapers…", "Generate with Agent…"] {
        assert!(shown.assert_visible(Role::MenuItem, name).disabled, "{name}");
    }
    keys(cx, "escape ctrl-shift-i ctrl-shift-o ctrl-shift-w");
    assert!(!cx.did_prompt_for_paths());
    read(&studio, cx, |s| assert!(s.page.is_none() && !s.busy));
    lever.check(cx, &fixture::provider(), false);
    resize(cx, 360., 420.);
    says(
        cx,
        "Provider Studio Images (studio) · Model coast-1 · https://example.org",
    );
    typed(cx, "Coast");
    keys(cx, "tab tab");
    tree(cx).assert_visible(Role::Button, "Generate");
}
