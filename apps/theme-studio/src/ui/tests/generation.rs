use super::{Studio, ThemeStore, click, drop_at_editor, init, window};
use crowbar_actions::appearance::{
    AppearancePaths, current_trial,
    drafts::{self, artwork_fixture as fixture},
};
use crowbar_ui::{UiPalette, assert_window_tree, sync_component_theme};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);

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

    fn open<'a>(&self, cx: &'a mut TestAppContext, light: bool) -> (Entity<Studio>, &'a mut VisualTestContext) {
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

    fn unchanged(&self) {
        let store = self.paths.theme_store();
        assert!(store.saved_appearance().unwrap().is_none());
        assert!(store.appearance_history().unwrap().is_empty());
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

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[gpui::test]
async fn disclosure_and_explicit_input_lead_to_private_review_by_keyboard_and_pointer(cx: &mut TestAppContext) {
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
        let (studio, cx) = session.open(cx, pointer);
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
        assert!(drafts::summaries(&session.paths).unwrap().is_empty());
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
        cx.condition(&studio, |s, _| s.reviewing_artwork() && !s.busy).await;
        cx.run_until_parked();
        let id = cx.read(|cx| {
            let s = studio.read(cx);
            assert!(s.live_edit(cx).is_none() && !s.desktop.showing());
            assert_eq!(s.previews.len(), 1);
            s.design.as_ref().unwrap().id().unwrap().to_owned()
        });
        for shortcut in ["ctrl-shift-a", "ctrl-shift-e", "ctrl-shift-s"] {
            keys(cx, shortcut);
            assert!(
                assert_window_tree(cx)
                    .find(Role::Status, "Keep the draft first.")
                    .is_some()
            );
        }
        let tree = assert_window_tree(cx);
        for label in ["Keep draft", "Discard artwork…"] {
            assert!(!tree.find(Role::Button, label).unwrap().hidden);
        }
        if pointer {
            click(cx, "Discard artwork…");
            click(cx, "Discard");
            assert!(drafts::summaries(&session.paths).unwrap().is_empty());
        } else {
            keys(cx, "ctrl-s");
            let draft = drafts::open_draft(&session.paths, &id).unwrap();
            assert_eq!(draft.revision(), 2);
            assert!(!draft.saved().unwrap().info.artwork);
        }
        session.unchanged();
    }
}

#[gpui::test]
async fn cancelling_in_flight_stops_the_exact_run_and_drops_a_late_picture(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    for (pointer, closing) in [(true, false), (false, false), (false, true)] {
        let session = Session::new();
        let (studio, cx) = session.open(cx, pointer);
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
        assert!(drafts::summaries(&session.paths).unwrap().is_empty());
        session.unchanged();
    }
}

#[gpui::test]
async fn the_last_window_waits_for_private_artwork_cleanup_even_after_escape(cx: &mut TestAppContext) {
    const CHILD: &str = "CROWBAR_TEST_ARTWORK_CLOSE";
    let Ok(keys_to_close) = std::env::var(CHILD) else {
        for keys in ["ctrl-q", "escape ctrl-q"] {
            let root = tempfile::tempdir().unwrap();
            let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
            let _writer = store.lock_appearance().unwrap();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ui::tests::generation::the_last_window_waits_for_private_artwork_cleanup_even_after_escape",
                ])
                .env(CHILD, keys)
                .env("TMPDIR", root.path())
                .env(crowbar_actions::root_helper::ENV_THREAD_ID, "opening-thread")
                .output()
                .unwrap();
            assert!(child.status.success(), "{child:?}");
            let drafts = store.config_dir().join("theme-drafts");
            assert!(fs::read_dir(drafts).unwrap().next().is_none());
            assert!(
                !fs::read_dir(root.path()).unwrap().any(|e| e
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"artwork-"))
            );
        }
        return;
    };
    cx.executor().allow_parking();
    cx.update(init);
    let root = std::env::temp_dir();
    let store = ThemeStore::new(root.join("config"), root.join("system"));
    let session = Session::for_store(tempfile::tempdir().unwrap(), &store);
    let (studio, cx) = session.open(cx, true);
    let status = fixture::provider();
    session.check(cx, &status, false);
    cx.simulate_input("Shoreline");
    cx.run_until_parked();
    let peer = session.serve(&status);
    click(cx, "Generate");
    let request = peer.join().unwrap();
    assert_eq!(request["prompt"], "Shoreline");
    let drafts = store.config_dir().join("theme-drafts");
    let until = Instant::now() + WAIT;
    while !fs::read_dir(&drafts).is_ok_and(|mut entries| entries.next().is_some()) {
        assert!(Instant::now() < until, "waiting for draft staging");
        thread::sleep(Duration::from_millis(5));
    }
    keys(cx, &keys_to_close);
    cx.simulate_resize(size(px(213.), px(104.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Cancel").unwrap().disabled);
    cx.condition(&studio, |s, _| s.generation.is_none()).await;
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
        let (studio, cx) = session.open(cx, index == 0);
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
        assert!(drafts::summaries(&session.paths).unwrap().is_empty());
        session.unchanged();
    }
}

#[gpui::test]
async fn generation_failure_keeps_the_prompt_and_a_changed_destination_receives_nothing(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.open(cx, true);
    session.check(cx, &fixture::provider(), false);
    cx.simulate_input("Silver clouds");
    cx.run_until_parked();
    for (changed, message) in [
        (false, "Image generation failed. No draft created."),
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
        assert!(drafts::summaries(&session.paths).unwrap().is_empty());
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
    assert!(drafts::summaries(&session.paths).unwrap().is_empty());
    keys(cx, "escape");
    assert!(cx.read(|cx| studio.read(cx).generation.is_none()));
}

#[gpui::test]
async fn an_unavailable_recheck_can_open_local_patterns_without_sending_the_prompt(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.open(cx, false);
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
    assert!(drafts::summaries(&session.paths).unwrap().is_empty());
    session.unchanged();
}

#[gpui::test]
async fn a_new_review_waits_for_the_person_to_leave_their_unsaved_design(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.open(cx, false);
    keys(cx, "ctrl-n c o v e");
    assert!(cx.read(|cx| studio.read(cx).draft.is_dirty()));
    let status = fixture::provider();
    session.check(cx, &status, false);
    cx.simulate_input("Sea foam");
    let peer = session.serve(&status);
    keys(cx, "tab tab enter");
    assert_eq!(peer.join().unwrap()["prompt"], "Sea foam");
    cx.condition(&studio, |s, _| s.draft.confirming_close && !s.busy).await;
    cx.run_until_parked();
    click(cx, "Keep editing");
    cx.read(|cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().name, "cove");
        assert!(s.draft.is_dirty() && !s.reviewing_artwork());
        assert_eq!(s.library.drafts.len(), 1);
        assert!(s.library.drafts[0].info.artwork);
    });
    keys(cx, "ctrl-b home enter");
    click(cx, "Discard & open");
    cx.read(|cx| assert!(studio.read(cx).reviewing_artwork()));
    session.unchanged();
}

#[gpui::test]
fn a_small_window_keeps_the_recipient_and_send_action_together(cx: &mut TestAppContext) {
    cx.update(init);
    let session = Session::new();
    let (studio, cx) = session.open(cx, false);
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
fn a_full_draft_can_request_separate_artwork_without_replacing_a_picture(cx: &mut TestAppContext) {
    cx.update(init);
    let session = Session::new();
    let mut draft = drafts::Draft::blank();
    draft.name = "Collection".into();
    for index in 0..drafts::PICTURE_LIMIT {
        let picture = session.reference.with_file_name(format!("Picture-{index}.png"));
        image::RgbImage::from_pixel(16, 9, image::Rgb([index as u8, 146, 184]))
            .save(&picture)
            .unwrap();
        draft.picture(&picture, drafts::PictureUse::Add).unwrap();
    }
    let before = drafts::save_draft(&session.paths, &draft).unwrap();
    let (studio, cx) = session.open(cx, true);
    keys(cx, "ctrl-b home enter");
    assert!(assert_window_tree(cx).find(Role::Button, "Agent artwork…").is_some());
    session.check(cx, &fixture::provider(), false);
    assert!(
        assert_window_tree(cx)
            .find(Role::TextInput, "Wallpaper prompt")
            .is_some()
    );
    keys(cx, "escape");
    session.check(cx, &fixture::inactive("off"), false);
    click(cx, "Generate");
    assert!(cx.read(|cx| studio.read(cx).art.open()));
    let after = drafts::open_draft(&session.paths, "collection").unwrap();
    assert_eq!(after.saved(), before.saved());
    session.unchanged();
}
