use super::{Studio, ThemeStore, click, drop_at_editor, init, keys, open, window};
use crowbar_actions::appearance::{
    AppearancePaths, current_trial,
    library::{self, artwork_fixture as fixture},
};
use crowbar_ui::{UiPalette, assert_window_tree, sync_component_theme};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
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

struct Session {
    _dir: tempfile::TempDir,
    paths: AppearancePaths,
    listener: UnixListener,
    reference: PathBuf,
}

impl Session {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
        Self::for_store(dir, &store)
    }

    fn for_store(dir: tempfile::TempDir, store: &ThemeStore) -> Self {
        let root = dir.path();
        let mut paths = AppearancePaths::from(store);
        let listener = fixture::bind(&mut paths, root.join("lever")).unwrap();
        let reference = root.join("Coastal colors.png");
        image::RgbImage::from_pixel(32, 18, image::Rgb([25, 146, 184]))
            .save(&reference)
            .unwrap();
        Self {
            _dir: dir,
            paths,
            listener,
            reference,
        }
    }

    fn window<'a>(&self, cx: &'a mut TestAppContext, light: bool) -> (Entity<Studio>, &'a mut VisualTestContext) {
        let (studio, cx) = window(cx, self.paths.theme_store(), None);
        let palette = UiPalette::from_theme(&if light {
            crowbar_theme::builtin::nullkeel_light()
        } else {
            crowbar_theme::builtin::nullkeel_dark()
        });
        cx.update(|_, cx| {
            sync_component_theme(palette, cx);
            studio.update(cx, |s, cx| {
                s.paths = self.paths.clone();
                s.palette = palette;
                cx.notify();
            });
        });
        cx.run_until_parked();
        (studio, cx)
    }

    fn check(&self, cx: &mut VisualTestContext, status: &Value, pointer: bool) {
        thread::scope(|scope| {
            scope.spawn(|| drop(fixture::status(&self.listener, status).unwrap()));
            if pointer {
                click(cx, "Agent artwork…");
            } else {
                keys(cx, "ctrl-shift-i");
            }
        });
    }

    fn personal(&self) -> usize {
        let library = self.paths.theme_store().library();
        let personal = |entry: &&library::LibraryTheme| entry.origin == library::ThemeOrigin::Personal;
        library.iter().filter(personal).count()
    }

    fn unchanged(&self) {
        let store = self.paths.theme_store();
        assert!(store.saved_appearance().unwrap().is_none());
        assert_eq!(self.personal(), 0);
        assert!(current_trial(&self.paths).unwrap().is_none());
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
}

#[gpui::test]
async fn disclosure_and_explicit_input_lead_to_a_new_unsaved_theme_by_keyboard_and_pointer(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    for (pointer, status, disclosure) in [
        (
            true,
            fixture::provider(),
            "Provider Studio Images (studio) · Model coast-1 · https://example.org",
        ),
        (false, fixture::harness(), "Harness Work (work) · Model gemini-4-neon"),
    ] {
        let session = Session::new();
        let (studio, cx) = session.window(cx, pointer);
        session.check(cx, &status, pointer);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Generate").unwrap().disabled);
        assert!(!tree.find(Role::Status, disclosure).unwrap().hidden);
        assert!(!tree.find(Role::TextInput, "Wallpaper prompt").unwrap().hidden);
        assert!(tree.find(Role::Status, "No reference image").is_some());
        assert!(!cx.did_prompt_for_paths());
        drop_at_editor(cx, vec![session.reference.clone()]);
        keys(cx, "ctrl-b ctrl-s ctrl-o ctrl-shift-g");
        assert!(!cx.did_prompt_for_paths());
        cx.simulate_input("Wind over sand");
        cx.run_until_parked();
        if pointer {
            click(cx, "Choose reference…");
            cx.simulate_path_prompt_response(|options| {
                assert!(options.files && !options.multiple && !options.directories);
                Some(vec![session.reference.clone()])
            });
            cx.run_until_parked();
            let reference = format!("Reference · {}", session.reference.display());
            assert!(!assert_window_tree(cx).find(Role::Status, &reference).unwrap().hidden);
            click(cx, "Change reference…");
            cx.simulate_path_prompt_response(|_| None);
            cx.run_until_parked();
            assert!(assert_window_tree(cx).find(Role::Status, &reference).is_some());
        } else {
            keys(cx, "tab enter");
            cx.simulate_path_prompt_response(|_| Some(vec![session.reference.clone()]));
            cx.run_until_parked();
            keys(cx, "tab enter");
            assert!(
                assert_window_tree(cx)
                    .find(Role::Status, "No reference image")
                    .is_some()
            );
            keys(cx, "shift-tab tab tab");
        }
        assert!(!assert_window_tree(cx).find(Role::Button, "Generate").unwrap().disabled);
        assert_eq!(session.personal(), 0);
        let peer = session.serve(&status);
        if pointer {
            click(cx, "Generate");
        } else {
            keys(cx, "enter");
        }
        let request = peer.join().unwrap();
        assert_eq!(request["op"], "generate-image");
        assert_eq!(request["prompt"], "Wind over sand");
        assert_eq!(request["aspect_ratio"], "16:9");
        if pointer {
            assert_eq!(request["reference_images"], json!([session.reference]));
            assert_eq!(request["backend"], "provider");
            assert_eq!(request["provider"], "studio");
            assert_eq!(request["expected_provider"], status["image_generation"]["providers"][0]);
            assert_eq!(request["model"], "coast-1");
        } else {
            assert!(request.get("reference_images").is_none());
            assert_eq!(request["backend"], "harness");
            assert_eq!(request["provider"], "work");
            assert_eq!(request["model"], "gemini-4-neon");
            assert!(request.get("expected_provider").is_none());
        }
        cx.condition(&studio, |s, _| s.design.is_some() && !s.busy).await;
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            let theme = s.design.as_ref().unwrap();
            assert!(theme.id().is_none() && s.guard.is_dirty());
            assert_eq!(theme.accent.rgb(), 0x1992b8);
            assert_eq!(s.previews.len(), 1);
            assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        });
        session.unchanged();
    }
}

#[gpui::test]
async fn cancelling_in_flight_stops_the_exact_run_and_drops_a_late_picture(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    for (pointer, closing) in [(true, false), (false, false), (false, true)] {
        let session = Session::new();
        let (studio, cx) = session.window(cx, pointer);
        let launcher = session.reference.with_file_name("launcher");
        let desktop = UnixListener::bind(&launcher).unwrap();
        desktop.set_nonblocking(true).unwrap();
        cx.update(|_, cx| {
            studio.update(cx, |s, _| {
                s.paths = session.paths.clone().with_launcher_socket(launcher);
            });
        });
        let status = if pointer {
            fixture::provider()
        } else {
            fixture::harness()
        };
        session.check(cx, &status, pointer);
        cx.simulate_input("Dunes");
        cx.run_until_parked();
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let session = &session;
            let server = scope.spawn(move || {
                let mut peer = fixture::status(&session.listener, &status).unwrap();
                let until = Instant::now() + WAIT;
                let request = peer.read_frame_before::<Value>(until).unwrap();
                let late = fixture::generated(&request, &fs::read(&session.reference).unwrap(), 32, 18).unwrap();
                tx.send(()).unwrap();
                let cancel = peer.read_frame_before::<Value>(until).unwrap();
                assert_eq!(
                    cancel,
                    json!({"op":"cancel-capability","request_id":request["request_id"]})
                );
                let _ = peer.write_frame_before(&late, until);
            });
            if pointer {
                click(cx, "Generate");
            } else {
                keys(cx, "tab tab enter");
            }
            rx.recv_timeout(WAIT).unwrap();
            let tree = assert_window_tree(cx);
            assert!(tree.find(Role::Status, "Generating wallpaper…").is_some());
            assert!(tree.find(Role::Button, "Generate").is_none());
            assert!(!tree.find(Role::Button, "Cancel").unwrap().disabled);
            keys(cx, "ctrl-shift-i ctrl-s ctrl-shift-a ctrl-o");
            assert!(!cx.did_prompt_for_paths());
            if pointer {
                cx.simulate_resize(size(px(213.), px(104.)));
                click(cx, "Cancel");
            } else if closing {
                keys(cx, "ctrl-q");
            } else {
                keys(cx, "tab shift-tab escape");
            }
            server.join().unwrap();
        });
        cx.condition(&studio, |s, _| s.generation.is_none()).await;
        cx.run_until_parked();
        cx.read(|cx| {
            let s = studio.read(cx);
            assert!(s.design.is_none() && s.generation.is_none() && !s.busy);
            assert!(closing || s.message.contains("cancelled"));
            assert!(!s.desktop.showing() && s.live_edit(cx).is_none());
        });
        assert_eq!(desktop.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(session.personal(), 0);
        session.unchanged();
    }
}

#[gpui::test]
async fn the_last_window_waits_for_artwork_cleanup_even_after_escape(cx: &mut TestAppContext) {
    const CHILD: &str = "CROWBAR_TEST_ARTWORK_CLOSE";
    let Ok(keys_to_close) = std::env::var(CHILD) else {
        for keys in ["ctrl-q", "escape ctrl-q"] {
            let root = tempfile::tempdir().unwrap();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ui::tests::generation::the_last_window_waits_for_artwork_cleanup_even_after_escape",
                ])
                .env(CHILD, keys)
                .env("TMPDIR", root.path())
                .output()
                .unwrap();
            assert!(child.status.success(), "{child:?}");
        }
        return;
    };
    let staged = || {
        fs::read_dir(std::env::temp_dir())
            .unwrap()
            .any(|e| e.unwrap().file_name().as_encoded_bytes().starts_with(b"artwork-"))
    };
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.window(cx, true);
    let status = fixture::provider();
    session.check(cx, &status, false);
    cx.simulate_input("Shoreline");
    cx.run_until_parked();
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let session = &session;
        scope.spawn(move || {
            let mut peer = fixture::status(&session.listener, &status).unwrap();
            let until = Instant::now() + WAIT;
            let request = peer.read_frame_before::<Value>(until).unwrap();
            assert_eq!(request["prompt"], "Shoreline");
            tx.send(()).unwrap();
            assert_eq!(
                peer.read_frame_before::<Value>(until).unwrap()["op"],
                "cancel-capability"
            );
        });
        click(cx, "Generate");
        rx.recv_timeout(WAIT).unwrap();
        assert!(staged());
        keys(cx, &keys_to_close);
    });
    cx.condition(&studio, |s, _| s.generation.is_none()).await;
    assert!(!staged());
    cx.run_until_parked();
    assert!(cx.read(|cx| cx.windows().is_empty()));
    session.unchanged();
}

#[gpui::test]
fn ambiguous_off_and_missing_backends_offer_settings_and_the_local_generator(cx: &mut TestAppContext) {
    cx.update(init);
    for (index, (state, reason)) in [
        ("ambiguous", "Choose a default"),
        ("unavailable", "is unavailable"),
        ("off", "is off"),
    ]
    .into_iter()
    .enumerate()
    {
        let session = Session::new();
        let (studio, cx) = session.window(cx, index == 0);
        session.check(cx, &fixture::inactive(state), index != 1);
        let tree = assert_window_tree(cx);
        assert!(tree.controls.iter().any(|node| node.role == Role::Status
            && node.name.contains(reason)
            && node.name.contains("Lever Settings")
            && node.name.contains("Generate")));
        assert!(tree.find(Role::TextInput, "Wallpaper prompt").is_none());
        assert!(!cx.did_prompt_for_paths());
        if index == 0 {
            keys(cx, "tab enter");
        } else {
            click(cx, "Generate");
        }
        cx.read(|cx| assert!(studio.read(cx).art.open()));
        assert_eq!(session.personal(), 0);
        session.unchanged();
    }
}

#[gpui::test]
async fn generation_failure_keeps_the_prompt_and_a_changed_destination_receives_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.window(cx, true);
    session.check(cx, &fixture::provider(), false);
    cx.simulate_input("Silver clouds");
    cx.run_until_parked();
    for (changed, message) in [
        (false, "Image generation failed. Nothing was saved."),
        (
            true,
            "This artwork offer could not be confirmed. Check image generation again.",
        ),
    ] {
        thread::scope(|scope| {
            scope.spawn(|| {
                let status = if changed {
                    fixture::harness()
                } else {
                    fixture::provider()
                };
                let mut peer = fixture::status(&session.listener, &status).unwrap();
                let until = Instant::now() + WAIT;
                if changed {
                    assert!(peer.read_frame_before::<Value>(until).is_err());
                } else {
                    let request = peer.read_frame_before::<Value>(until).unwrap();
                    assert_eq!(request["prompt"], "Silver clouds");
                    peer.write_frame_before(
                        &json!({"reply":"error","code":"error","message":"hidden details"}),
                        until,
                    )
                    .unwrap();
                }
            });
            click(cx, "Generate");
        });
        cx.condition(&studio, |s, _| {
            s.generation.as_ref().is_some_and(|page| !page.running())
        })
        .await;
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, message).is_some());
        assert_eq!(
            tree.find(Role::TextInput, "Wallpaper prompt").unwrap().value.as_deref(),
            Some("Silver clouds")
        );
        assert_eq!(session.personal(), 0);
        session.unchanged();
    }
    assert!(assert_window_tree(cx).find(Role::Button, "Generate").is_none());
    cx.simulate_input(" at dusk");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Check again").is_some());
    for status in [fixture::inactive("ambiguous"), fixture::harness()] {
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut peer = fixture::status(&session.listener, &status).unwrap();
                assert!(peer.read_frame_before::<Value>(Instant::now() + WAIT).is_err());
            });
            click(cx, "Check again");
        });
        if status["image_generation"]["state"] == "ambiguous" {
            let tree = assert_window_tree(cx);
            assert!(tree.find(Role::Button, "Generate").is_none());
            assert!(tree.controls.iter().any(|node| node.name.contains("Lever Settings")));
        }
    }
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Status, "Harness Work (work) · Model gemini-4-neon")
            .is_some()
    );
    assert_eq!(
        tree.find(Role::TextInput, "Wallpaper prompt").unwrap().value.as_deref(),
        Some("Silver clouds at dusk")
    );
    assert_eq!(session.personal(), 0);
    keys(cx, "escape");
    assert!(cx.read(|cx| studio.read(cx).generation.is_none()));
}

#[gpui::test]
async fn an_unavailable_recheck_can_open_local_patterns_without_sending_the_prompt(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.window(cx, false);
    session.check(cx, &fixture::provider(), true);
    cx.simulate_input("Winter fog");
    cx.run_until_parked();
    for button in ["Generate", "Check again"] {
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut peer = fixture::status(&session.listener, &fixture::inactive("off")).unwrap();
                assert!(peer.read_frame_before::<Value>(Instant::now() + WAIT).is_err());
            });
            click(cx, button);
        });
        cx.condition(&studio, |s, _| {
            !s.busy && s.generation.as_ref().is_some_and(|page| !page.running())
        })
        .await;
        cx.run_until_parked();
    }
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Generate").is_none());
    assert!(!tree.find(Role::Button, "Generate locally…").unwrap().hidden);
    assert!(tree.controls.iter().any(|node| node.name.contains("Lever Settings")));
    keys(cx, "tab tab tab enter");
    cx.read(|cx| {
        let s = studio.read(cx);
        assert!(s.generation.is_none() && s.art.open());
    });
    session.listener.set_nonblocking(true).unwrap();
    assert_eq!(
        session.listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(session.personal(), 0);
    session.unchanged();
}

#[gpui::test]
async fn a_generated_picture_joins_the_open_theme_and_keeps_its_unsaved_edits(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.window(cx, false);
    keys(cx, "ctrl-n c o v e ctrl-2");
    let colors = cx.read(|cx| studio.read(cx).design.as_ref().unwrap().colors());
    let status = fixture::provider();
    session.check(cx, &status, false);
    cx.simulate_input("Sea foam");
    let peer = session.serve(&status);
    keys(cx, "tab tab enter");
    assert_eq!(peer.join().unwrap()["prompt"], "Sea foam");
    cx.condition(&studio, |s, _| s.generation.is_none() && !s.busy).await;
    cx.run_until_parked();
    cx.read(|cx| {
        let s = studio.read(cx);
        let theme = s.design.as_ref().unwrap();
        assert_eq!((theme.name.as_str(), theme.pictures().len()), ("cove", 1));
        assert_eq!(theme.colors(), colors);
        assert_eq!(s.previews.len(), 1);
        assert!(s.guard.is_dirty() && !s.guard.confirming_close);
    });
    session.unchanged();
    keys(cx, "ctrl-s");
    assert_eq!(
        session.paths.theme_store().get_theme("cove").unwrap().backgrounds.len(),
        1
    );
}

#[gpui::test]
fn a_small_window_keeps_the_recipient_and_send_action_together(cx: &mut TestAppContext) {
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.window(cx, false);
    cx.simulate_resize(size(px(320.), px(260.)));
    session.check(cx, &fixture::provider(), false);
    let tree = assert_window_tree(cx);
    assert!(!tree.find(Role::TextInput, "Wallpaper prompt").unwrap().hidden);
    cx.simulate_input("Coast");
    keys(cx, "tab tab");
    let tree = assert_window_tree(cx);
    let target = tree
        .find(
            Role::Status,
            "Provider Studio Images (studio) · Model coast-1 · https://example.org",
        )
        .unwrap();
    assert!(!target.hidden);
    let send = tree.find(Role::Button, "Generate").unwrap();
    assert!(!send.disabled && !send.hidden);
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let target = target.bounds.unwrap();
    let send = send.bounds.unwrap();
    assert!(
        target.y0 >= 0. && target.y1 <= send.y0 && send.y1 <= 260. * scale,
        "{target:?} {send:?}"
    );
    keys(cx, "escape");
    assert!(cx.read(|cx| studio.read(cx).generation.is_none()));
    session.unchanged();
}

#[gpui::test]
fn a_full_theme_has_no_room_for_agent_artwork(cx: &mut TestAppContext) {
    cx.update(init);
    let session = Session::new();
    let mut theme = library::WorkingTheme::blank();
    theme.name = "Collection".into();
    for index in 0..library::PICTURE_LIMIT {
        let picture = session.reference.with_file_name(format!("Picture-{index}.png"));
        image::RgbImage::from_pixel(16, 9, image::Rgb([index as u8, 146, 184]))
            .save(&picture)
            .unwrap();
        theme
            .picture(&session.paths, &picture, library::PictureUse::Add)
            .unwrap();
    }
    library::save_theme(&session.paths, &theme).unwrap();
    let (studio, cx) = session.window(cx, true);
    open(&studio, cx, "collection");
    let tree = assert_window_tree(cx);
    for name in ["Agent artwork…", "Add image…"] {
        assert!(tree.find(Role::Button, name).unwrap().disabled, "{name}");
    }
    keys(cx, "ctrl-shift-i");
    cx.read(|cx| {
        let s = studio.read(cx);
        assert!(s.generation.is_none() && s.decision.is_none() && !s.busy);
    });
}

#[gpui::test]
fn checking_agent_artwork_offers_local_generation_without_a_picture_or_a_model(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Agent artwork…");
    assert!(!cx.did_prompt_for_paths());
    assert!(
        assert_window_tree(cx)
            .find(
                Role::Status,
                "Image generation is unavailable. Check Lever Settings or use Generate for local wallpapers."
            )
            .is_some()
    );
    keys(cx, "enter");
    cx.read(|cx| assert!(studio.read(cx).design.is_none()));
    keys(cx, "ctrl-shift-i");
    click(cx, "Generate");
    assert!(assert_window_tree(cx).find(Role::Button, "Add wallpaper").is_some());
    keys(cx, "escape");
    assert!(store.saved_appearance().unwrap().is_none());
}
