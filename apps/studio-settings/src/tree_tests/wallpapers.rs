mod lock_screen;

use super::{
    add_harbor,
    compact::{focused, resize, visible},
    tests::{apply_theme, click_control, fake_backends, keypress, search_theme, set},
};
use crate::{
    Settings,
    pages::{Backends, PageId},
};
use crowbar_actions::appearance::{self, AppearancePaths, PreferenceEdits, library::artwork_fixture as fixture};
use crowbar_theme::{typography::TextSize, wallpaper::Fit};
use crowbar_ui::{assert_window_tree, bind_text_input_keys};
use gpui::{Entity, Role, TestAppContext, Toggled, VisualTestContext, point, px};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const PROMPT: &str = "Describe a wallpaper";

struct Account {
    dir: tempfile::TempDir,
    paths: AppearancePaths,
    started: Arc<Mutex<Vec<crowbar_actions::apps::AppsStartArgs>>>,
}

impl Account {
    fn open(
        cx: &mut TestAppContext,
        prepare: impl FnOnce(&tempfile::TempDir, &mut AppearancePaths),
    ) -> (Self, Entity<Settings>, &mut VisualTestContext) {
        Self::open_drawn(cx, false, prepare)
    }

    fn open_drawn(
        cx: &mut TestAppContext,
        draw_pictures: bool,
        prepare: impl FnOnce(&tempfile::TempDir, &mut AppearancePaths),
    ) -> (Self, Entity<Settings>, &mut VisualTestContext) {
        Self::open_prepared(cx, |dir, paths, backends| {
            backends.draw_pictures = draw_pictures;
            prepare(dir, paths);
        })
    }

    fn open_prepared(
        cx: &mut TestAppContext,
        prepare: impl FnOnce(&tempfile::TempDir, &mut AppearancePaths, &mut Backends),
    ) -> (Self, Entity<Settings>, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        let (mut paths, mut backends) = fake_backends(&dir);
        prepare(&dir, &mut paths, &mut backends);
        let started = Arc::new(Mutex::new(Vec::new()));
        let starts = started.clone();
        backends.start_app = Arc::new(move |args| {
            starts.lock().unwrap().push(args.clone());
            Ok(())
        });
        cx.executor().allow_parking();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let account = Self {
            dir,
            paths: paths.clone(),
            started,
        };
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Wallpapers, w, cx));
        resize(cx, 1200., 900.);
        (account, view, cx)
    }

    fn shows(&self) -> appearance::Appearance {
        appearance::get(&self.paths).unwrap()
    }

    fn picture(&self, name: &str, color: [u8; 3]) -> PathBuf {
        let path = self.dir.path().join(name);
        image::RgbImage::from_pixel(32, 18, image::Rgb(color))
            .save(&path)
            .unwrap();
        path
    }

    fn own(&self) -> Vec<String> {
        names(self.paths.pictures_dir())
    }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn drop_files(cx: &mut VisualTestContext, files: Vec<PathBuf>) {
    use gpui::{ExternalPaths, FileDropEvent};
    let position = point(px(700.), px(400.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(files.into_iter().collect()),
    });
    cx.run_until_parked();
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
}

fn card(cx: &mut VisualTestContext, name: &str) -> Option<Toggled> {
    let report = assert_window_tree(cx);
    report.find(Role::RadioButton, &format!("Wallpaper: {name}"))?.toggled
}

#[gpui::test]
fn choosing_a_wallpaper_applies_it_at_once_without_changing_the_theme_and_undo_returns(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    assert_eq!(card(cx, "Signal Feather"), Some(Toggled::True));
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    let shown = account.shows();
    assert_eq!(shown.wallpaper_choice.as_deref(), Some("harbor/harbor-east.png"));
    assert_eq!(shown.theme_id, "nullkeel-dark");
    assert_eq!(card(cx, "Harbor East"), Some(Toggled::True));
    assert_eq!(card(cx, "Signal Feather"), Some(Toggled::False));
    visible(cx, Role::Heading, "Wallpaper: Harbor East");
    click_control(cx, Role::RadioButton, "Wallpaper: Gradient");
    assert_eq!(account.shows().wallpaper_choice.as_deref(), Some("@gradient"));
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Create theme from wallpaper")
            .unwrap()
            .disabled,
        "a gradient has no picture to take colors from"
    );
    keypress(cx, "ctrl-z");
    assert_eq!(
        account.shows().wallpaper_choice.as_deref(),
        Some("harbor/harbor-east.png")
    );
    click_control(cx, Role::Button, "Undo the last change");
    assert_eq!(account.shows().wallpaper_choice.as_deref(), Some("@gradient"));
}

#[gpui::test]
fn arrows_move_through_the_whole_gallery_and_only_enter_changes_the_desktop(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let before = account.shows();
    keypress(cx, "ctrl-f");
    focused(cx, Role::TextInput, "Search wallpapers");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Wallpaper: Signal Feather");
    keypress(cx, "home");
    focused(cx, Role::RadioButton, "Wallpaper: Solid");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Wallpaper: Gradient");
    resize(cx, 760., 560.);
    let mut last = String::new();
    for key in ["down", "pagedown", "end", "home", "down", "up", "end", "right"] {
        keypress(cx, key);
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let card = report.controls.iter().find(|control| control.id == tree.focus).unwrap();
        assert_eq!(card.role, Role::RadioButton, "{key}");
        let name = card.name.clone();
        visible(cx, Role::RadioButton, &name);
        if key == "right" {
            assert_eq!(name, last, "nothing follows the last wallpaper");
        }
        last = name;
    }
    assert_eq!(account.shows(), before);
    assert!(cx.read(|cx| f32::from(view.read(cx).content().offset().y)) < 0.);
    keypress(cx, "enter");
    assert_eq!(account.shows().revision, before.revision + 1);
}

#[gpui::test]
fn filters_and_search_keep_the_wallpaper_and_say_when_nothing_matches(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    click_control(cx, Role::RadioButton, "Wallpapers of the current theme");
    assert!(card(cx, "Solid").is_some() && card(cx, "Harbor East").is_none());
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Generated wallpapers");
    let tree = assert_window_tree(cx);
    assert!(
        tree.controls
            .iter()
            .any(|node| node.role == Role::Status && node.name.starts_with("Nothing generated yet."))
    );
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "My images");
    click_control(cx, Role::RadioButton, "All wallpapers");
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor west");
    cx.run_until_parked();
    assert!(card(cx, "Harbor West").is_some() && card(cx, "Harbor East").is_none());
    cx.simulate_input(" nowhere");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(
        tree.controls
            .iter()
            .any(|node| node.name.starts_with("No wallpapers match “harbor west nowhere”."))
    );
    keypress(cx, "escape");
    focused(cx, Role::RadioButton, "Wallpaper: Signal Feather");
    assert_eq!(
        account.shows().wallpaper_choice.as_deref(),
        Some("nullkeel-dark/signal-feather.png")
    );
}

#[gpui::test]
fn every_adjustment_works_by_pointer_and_keyboard_and_dimming_is_saved_once(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    click_control(cx, Role::RadioButton, "Center");
    assert_eq!(account.shows().wallpaper_adjustments.fit, Fit::Center);
    keypress(cx, "left");
    focused(cx, Role::RadioButton, "Fit");
    assert_eq!(account.shows().wallpaper_adjustments.fit, Fit::Fit);
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Dim");
    let before = account.shows().revision;
    for key in ["right", "right", "right", "left"] {
        keypress(cx, key);
    }
    let slider = assert_window_tree(cx).find(Role::Slider, "Dim").unwrap().value.clone();
    assert_eq!(slider.as_deref(), Some("10%"));
    assert_eq!(account.shows().revision, before, "steps settle before they are saved");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    let dimmed = account.shows();
    assert_eq!(
        (dimmed.wallpaper_adjustments.dim.percent(), dimmed.revision),
        (10, before + 1)
    );
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Tint to theme");
    keypress(cx, "space");
    assert!(account.shows().wallpaper_adjustments.tint);
    click_control(cx, Role::Switch, "Keep across theme changes");
    assert!(account.shows().wallpaper_pinned);
    let slider = assert_window_tree(cx)
        .find(Role::Slider, "Dim")
        .unwrap()
        .bounds
        .unwrap();
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    let at = |along: f64| {
        let x = (slider.x0 + (slider.x1 - slider.x0) * along) / scale;
        point(px(x as f32), px((f64::midpoint(slider.y0, slider.y1) / scale) as f32))
    };
    let before = account.shows().revision;
    cx.simulate_mouse_down(at(0.2), gpui::MouseButton::Left, gpui::Modifiers::none());
    for along in [0.3, 0.5, 0.99] {
        cx.simulate_mouse_move(at(along), gpui::MouseButton::Left, gpui::Modifiers::none());
    }
    assert_eq!(account.shows().revision, before);
    cx.simulate_mouse_up(at(0.99), gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    let dragged = account.shows();
    assert_eq!(
        (dragged.wallpaper_adjustments.dim.percent(), dragged.revision),
        (80, before + 1)
    );
    apply_theme(&account.paths, "nord", None);
    assert_eq!(
        account.shows().wallpaper_choice.as_deref(),
        Some("harbor/harbor-east.png")
    );
}

#[gpui::test]
fn a_plain_wallpaper_has_nothing_to_fit_or_tint(cx: &mut TestAppContext) {
    let (_account, _, cx) = Account::open(cx, |_, _| ());
    click_control(cx, Role::RadioButton, "Wallpaper: Solid");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::RadioButton, "Fill").unwrap().disabled);
    assert!(tree.find(Role::Switch, "Tint to theme").unwrap().disabled);
    assert!(!tree.find(Role::Switch, "Keep across theme changes").unwrap().disabled);
    assert!(!tree.find(Role::Slider, "Dim").unwrap().disabled);
}

#[gpui::test]
fn dropped_and_picked_images_join_the_gallery_and_leave_it_only_after_a_question(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let (sea, dune) = (
        account.picture("Sea.png", [9, 80, 120]),
        account.picture("Dune.png", [200, 150, 90]),
    );
    let before = account.shows();
    drop_files(cx, vec![sea.clone()]);
    focused(cx, Role::RadioButton, "Wallpaper: Sea");
    assert_eq!(account.own(), ["Sea.png"]);
    assert_eq!(account.shows(), before, "adding a picture does not change the desktop");
    keypress(cx, "ctrl-o");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(vec![dune.clone(), account.dir.path().join("missing.png")])
    });
    cx.run_until_parked();
    assert_eq!(account.own(), ["Dune.png", "Sea.png"]);
    let tree = assert_window_tree(cx);
    let failure = tree
        .controls
        .iter()
        .find(|node| node.name.starts_with("missing.png was not added."));
    assert!(failure.is_some());
    focused(cx, Role::RadioButton, "Wallpaper: Dune");
    keypress(cx, "enter");
    assert_eq!(account.shows().wallpaper_choice.as_deref(), Some("@added/Dune.png"));
    keypress(cx, "delete");
    visible(cx, Role::AlertDialog, "Move Dune to the Trash?");
    focused(cx, Role::Button, "Cancel");
    keypress(cx, "enter");
    assert_eq!(account.own(), ["Dune.png", "Sea.png"]);
    focused(cx, Role::RadioButton, "Wallpaper: Dune");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Remove Dune");
    keypress(cx, "enter");
    keypress(cx, "escape");
    keypress(cx, "delete");
    click_control(cx, Role::Button, "Move to Trash");
    assert_eq!(account.own(), ["Sea.png"]);
    assert_eq!(names(&account.dir.path().join("config/Trash/files")), ["Dune.png"]);
    assert!(card(cx, "Dune").is_none());
    assert_eq!(account.shows().wallpaper_origin, appearance::WallpaperKind::Personal);
    assert_eq!(
        fs::read(&sea).unwrap(),
        fs::read(account.paths.pictures_dir().join("Sea.png")).unwrap()
    );
    focused(cx, Role::RadioButton, "Wallpaper: Sea");
    keypress(cx, "delete");
    click_control(cx, Role::Button, "Move to Trash");
    assert!(account.own().is_empty());
    focused(cx, Role::RadioButton, "My images");
    let before = account.shows().revision;
    keypress(cx, "ctrl-z");
    assert_eq!(account.shows().revision, before + 1);
}

#[gpui::test]
fn theme_studio_opens_the_picture_on_the_desktop_by_its_path(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let sea = account.picture("Sea.png", [9, 80, 120]);
    drop_files(cx, vec![sea]);
    keypress(cx, "enter");
    click_control(cx, Role::Button, "Create theme from wallpaper");
    let started = account.started.lock().unwrap();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].id, "com.crowbaros.ThemeStudio.desktop");
    let file = account.paths.pictures_dir().join("Sea.png");
    assert_eq!(started[0].files, [file.to_str().unwrap()]);
}

#[gpui::test]
fn a_picture_from_another_app_is_shown_as_the_persons_own(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let (shown, _) = appearance::load_for_edit(&account.paths).unwrap();
    appearance::set_personal_wallpaper(&account.paths, &shown, (1, 1), 1, 1, &[3, 4, 5, 255]).unwrap();
    keypress(cx, "f5");
    visible(cx, Role::Heading, "Wallpaper: Your picture");
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Switch, "Keep across theme changes").unwrap().toggled,
        Some(Toggled::True)
    );
    assert!(tree.find(Role::Button, "Create theme from wallpaper").unwrap().disabled);
    let card = |node: &&crowbar_ui::TreeControl| node.name.starts_with("Wallpaper: ") && node.toggled.is_some();
    let mut cards = tree.controls.iter().filter(card);
    assert!(cards.all(|card| card.toggled == Some(Toggled::False)));
}

#[gpui::test]
fn a_refused_wallpaper_goes_back_with_a_plain_message(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let folder = account.paths.theme_store().user_themes_dir().join("harbor/backgrounds");
    fs::write(folder.join("harbor-east.png"), b"broken").unwrap();
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    assert_eq!(card(cx, "Harbor East"), Some(Toggled::False));
    assert_eq!(card(cx, "Signal Feather"), Some(Toggled::True));
    let tree = assert_window_tree(cx);
    assert!(
        tree.controls
            .iter()
            .any(|node| node.name.starts_with("The wallpaper was not applied."))
    );
}

#[gpui::test]
fn the_controls_stay_in_reach_in_small_windows_and_with_large_text(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    for text in [13, 20] {
        set(
            &account.paths,
            PreferenceEdits {
                text_size: TextSize::new(text),
                ..Default::default()
            },
        );
        super::tests::notify(cx, &view);
        for width in [316., 420., 620., 800., 980., 1500., 2600.] {
            resize(cx, width, 1800.);
            unfold(cx);
            let scale = f64::from(cx.update(|w, _| w.scale_factor()));
            let tree = assert_window_tree(cx);
            for (role, name) in [
                (Role::RadioButton, "Fill"),
                (Role::RadioButton, "Center"),
                (Role::Slider, "Dim"),
                (Role::Switch, "Keep across theme changes"),
                (Role::Button, "Create theme from wallpaper"),
                (Role::Button, "Lever Settings"),
                (Role::RadioButton, "My images"),
                (Role::TextInput, "Search wallpapers"),
                (Role::Button, "Add images…"),
                (Role::RadioButton, "Wallpaper: Solid"),
            ] {
                let bounds = tree
                    .find(role, name)
                    .unwrap_or_else(|| panic!("{name} at {width}"))
                    .bounds
                    .unwrap();
                assert!(
                    bounds.x0 >= 0. && bounds.x1 <= f64::from(width) * scale && bounds.width() >= 20.,
                    "{name} at {width}, text {text}: {bounds:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn tab_passes_the_gallery_in_one_step_and_keeps_every_control_in_view(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let images = (0..3).map(|index| account.picture(&format!("Sea {index}.png"), [9, 80, index * 40]));
    drop_files(cx, images.collect());
    for (width, height) in [(1200., 900.), (620., 420.), (316., 240.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-f");
        let mut passed = Vec::new();
        for _ in 0..40 {
            keypress(cx, "tab");
            let tree = crowbar_ui::capture_window_tree(cx).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            let control = report.controls.iter().find(|control| control.id == tree.focus).unwrap();
            let (role, name) = (control.role, control.name.clone());
            visible(cx, role, &name);
            if name == "Search wallpapers" {
                break;
            }
            passed.push(name);
        }
        let of_cards = |name: &&String| name.starts_with("Wallpaper: ") || name.starts_with("Remove ");
        let cards: Vec<_> = passed.iter().filter(of_cards).collect();
        assert_eq!(cards.len(), 2, "{width}: {passed:?}");
        for name in [
            "Fill",
            "Dim",
            "Tint to theme",
            "Keep across theme changes",
            "My images",
            "Add images…",
        ] {
            assert!(
                passed.iter().any(|passed| passed == name),
                "{name} at {width}: {passed:?}"
            );
        }
    }
}

fn lever(dir: &tempfile::TempDir, paths: &mut AppearancePaths) -> UnixListener {
    fixture::bind(paths, dir.path().join("lever")).unwrap()
}

async fn offered(view: &Entity<Settings>, cx: &mut VisualTestContext) {
    cx.condition(view, |this, _| this.pages.wallpapers.offers()).await;
    cx.run_until_parked();
}

#[gpui::test]
async fn a_generated_wallpaper_names_its_recipient_first_and_waits_to_be_chosen(cx: &mut TestAppContext) {
    let mut listener = None;
    let (account, view, cx) = Account::open(cx, |dir, paths| {
        let bound = lever(dir, paths);
        listener = Some(bound.try_clone().unwrap());
        thread::spawn(move || drop(fixture::status(&bound, &fixture::provider())));
    });
    offered(&view, cx).await;
    let before = account.shows();
    let tree = assert_window_tree(cx);
    let told = "Sends your description and six colors of the theme to coast-1 at Studio Images (example.org).";
    assert!(!tree.find(Role::Status, told).unwrap().hidden);
    assert!(tree.find(Role::Button, "Generate").unwrap().disabled);
    let reference = account.picture("Coast.png", [25, 146, 184]);
    click_control(cx, Role::Button, "Add a reference picture");
    cx.simulate_path_prompt_response(|_| Some(vec![reference.clone()]));
    cx.run_until_parked();
    let told =
        "Sends your description, six colors of the theme and Coast.png to coast-1 at Studio Images (example.org).";
    assert!(assert_window_tree(cx).find(Role::Status, told).is_some());
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("A misty coast");
    cx.run_until_parked();
    let bytes = fs::read(&reference).unwrap();
    let listener = listener.unwrap();
    let peer = thread::spawn(move || {
        let mut peer = fixture::status(&listener, &fixture::provider()).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let request = peer.read_frame_before::<Value>(until).unwrap();
        let made = fixture::generated(&request, &bytes, 32, 18).unwrap();
        peer.write_frame_before(&made, until).unwrap();
        request
    });
    keypress(cx, "enter");
    cx.condition(&view, |this, _| !this.pages.wallpapers.generating()).await;
    cx.run_until_parked();
    let request = peer.join().unwrap();
    let prompt = request["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with("A misty coast\n\nUse these colors: background #080d12"),
        "{prompt}"
    );
    assert_eq!(request["reference_images"], json!([reference]));
    assert_eq!(request["provider"], "studio");
    assert_eq!(account.shows(), before);
    assert_eq!(
        names(&account.paths.pictures_dir().join("Generated")),
        ["a-misty-coast.png"]
    );
    focused(cx, Role::RadioButton, "Wallpaper: A misty coast");
    keypress(cx, "enter");
    assert_eq!(
        account.shows().wallpaper_choice.as_deref(),
        Some("@generated/a-misty-coast.png")
    );
}

#[gpui::test]
async fn cancel_stops_the_request_and_keeps_the_words(cx: &mut TestAppContext) {
    let mut listener = None;
    let (account, view, cx) = Account::open(cx, |dir, paths| {
        let bound = lever(dir, paths);
        listener = Some(bound.try_clone().unwrap());
        thread::spawn(move || drop(fixture::status(&bound, &fixture::harness())));
    });
    offered(&view, cx).await;
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    click_control(cx, Role::CheckBox, "Match current theme colors");
    let listener = listener.unwrap();
    let (asked, waiting) = std::sync::mpsc::channel();
    let peer = thread::spawn(move || {
        let mut peer = fixture::status(&listener, &fixture::harness()).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let request = peer.read_frame_before::<Value>(until).unwrap();
        asked.send(()).unwrap();
        (request, peer.read_frame_before::<Value>(until).unwrap())
    });
    click_control(cx, Role::Button, "Generate");
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    click_control(cx, Role::Button, "Cancel");
    let (request, cancel) = peer.join().unwrap();
    assert_eq!(request["prompt"], "Dunes");
    assert_eq!(
        cancel,
        json!({"op":"cancel-capability","request_id":request["request_id"]})
    );
    cx.condition(&view, |this, _| !this.pages.wallpapers.generating()).await;
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::TextInput, PROMPT).unwrap().value.as_deref(),
        Some("Dunes")
    );
    assert!(tree.find(Role::Status, "Stopped. Nothing was saved.").is_some());
    assert!(account.own().is_empty());
}

#[gpui::test]
fn without_a_model_the_page_says_what_to_do_and_the_rest_still_works(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let told = "Image generation is unavailable. Set it up in Lever Settings.";
    visible(cx, Role::Status, told);
    assert!(assert_window_tree(cx).find(Role::TextInput, PROMPT).is_none());
    click_control(cx, Role::Button, "Lever Settings");
    assert_eq!(
        account.started.lock().unwrap()[0].link.as_deref(),
        Some("crowbar-lever-settings://capabilities")
    );
    click_control(cx, Role::Button, "Check again");
    click_control(cx, Role::RadioButton, "Wallpaper: Solid");
    assert_eq!(account.shows().wallpaper_choice.as_deref(), Some("@solid"));
}

fn unfold(cx: &mut VisualTestContext) {
    let tree = assert_window_tree(cx);
    if tree.find(Role::Button, "Adjust").is_some() && tree.find(Role::Slider, "Dim").is_none() {
        click_control(cx, Role::Button, "Adjust");
    }
}

fn told(cx: &mut VisualTestContext, role: Role, start: &str) -> bool {
    let tree = assert_window_tree(cx);
    let mut controls = tree.controls.iter();
    controls.any(|node| node.role == role && node.name.starts_with(start))
}

fn picks(cx: &mut VisualTestContext, name: &str) {
    click_control(cx, Role::RadioButton, &format!("Wallpaper: {name}"));
}

#[gpui::test]
fn a_new_image_with_the_name_of_a_removed_one_can_be_chosen(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let first = account.picture("Dune.png", [200, 150, 90]);
    drop_files(cx, vec![first]);
    keypress(cx, "enter");
    let old = account.shows();
    keypress(cx, "delete");
    click_control(cx, Role::Button, "Move to Trash");
    let second = account.picture("Dune.png", [10, 200, 30]);
    drop_files(cx, vec![second]);
    assert_eq!(card(cx, "Dune-2"), Some(Toggled::False));
    picks(cx, "Dune-2");
    assert_ne!(account.shows().wallpaper_revision, old.wallpaper_revision);
}

#[gpui::test]
fn choosing_an_image_again_shows_what_its_file_holds_now(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let dune = account.picture("Dune.png", [200, 150, 90]);
    drop_files(cx, vec![dune]);
    keypress(cx, "enter");
    let old = account.shows();
    keypress(cx, "enter");
    assert_eq!(account.shows(), old, "the same picture is not saved twice");
    let edited = account.picture("Edited.png", [10, 200, 30]);
    fs::copy(edited, account.paths.pictures_dir().join("Dune.png")).unwrap();
    keypress(cx, "enter");
    assert_ne!(account.shows().wallpaper_revision, old.wallpaper_revision);
}

#[gpui::test]
fn undo_takes_back_a_step_of_dim_that_is_not_saved_yet(cx: &mut TestAppContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    picks(cx, "Gradient");
    picks(cx, "Harbor East");
    click_control(cx, Role::RadioButton, "Fill");
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Dim");
    let before = account.shows();
    keypress(cx, "right");
    keypress(cx, "ctrl-z");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(account.shows(), before);
    let slider = assert_window_tree(cx).find(Role::Slider, "Dim").unwrap().value.clone();
    assert_eq!(slider.as_deref(), Some("0%"));
    keypress(cx, "right");
    picks(cx, "Gradient");
    keypress(cx, "ctrl-z");
    let undone = account.shows();
    assert_eq!(
        (undone.wallpaper_choice, undone.wallpaper_adjustments.dim.percent()),
        (before.wallpaper_choice, 5),
        "a step is saved before the change that follows it"
    );
}

#[gpui::test]
fn an_undo_that_changes_nothing_leaves_a_step_of_dim_to_be_saved(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    picks(cx, "Harbor East");
    click_control(cx, Role::RadioButton, "Fill");
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Dim");
    keypress(cx, "right");
    view.update_in(cx, |this, w, cx| {
        this.reload(&crate::Reload, w, cx);
        this.undo(&crate::Undo, w, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    let slider = assert_window_tree(cx).find(Role::Slider, "Dim").unwrap().value.clone();
    assert_eq!(slider.as_deref(), Some("5%"));
    assert_eq!(account.shows().wallpaper_adjustments.dim.percent(), 5);
}

#[gpui::test]
fn closing_saves_a_step_of_dim_first(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    click_control(cx, Role::RadioButton, "Fill");
    keypress(cx, "tab");
    keypress(cx, "right");
    assert!(!closes(&view, cx), "the step is saved first");
    cx.run_until_parked();
    assert_eq!(account.shows().wallpaper_adjustments.dim.percent(), 5);
    assert!(closes(&view, cx));
}

fn closes(view: &Entity<Settings>, cx: &mut VisualTestContext) -> bool {
    view.update_in(cx, Settings::request_window_close)
}

#[gpui::test]
fn every_dropped_image_is_added_even_while_others_are_copied(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};
    let (account, _, cx) = Account::open(cx, |_, _| ());
    let images: Vec<_> = (0..70)
        .map(|index| account.picture(&format!("Sea {index}.png"), [9, index, 40]))
        .collect();
    let late = account.picture("Late.png", [200, 9, 40]);
    let position = point(px(700.), px(400.));
    cx.update(|window, cx| {
        for files in [images, vec![late]] {
            for event in [
                FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(files.into_iter().collect()),
                },
                FileDropEvent::Submit { position },
            ] {
                window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
            }
        }
    });
    cx.run_until_parked();
    assert_eq!(account.own().len(), 71);
    assert!(told(cx, Role::Status, "Added 71 images."));
}

#[gpui::test]
fn a_reason_is_told_on_both_pages_until_the_next_choice(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let folder = account.paths.theme_store().user_themes_dir().join("harbor/backgrounds");
    fs::write(folder.join("harbor-east.png"), b"broken").unwrap();
    let failed = "The wallpaper was not applied.";
    picks(cx, "Harbor East");
    for page in [PageId::Wallpapers, PageId::Appearance, PageId::Wallpapers] {
        view.update_in(cx, |this, w, cx| this.select_page(page, w, cx));
        cx.run_until_parked();
        assert!(told(cx, Role::Status, failed), "{page:?}");
    }
    picks(cx, "Solid");
    assert!(!told(cx, Role::Status, failed));
}

#[gpui::test]
fn a_record_that_cannot_be_read_offers_the_same_way_back_as_appearance(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    picks(cx, "Solid");
    fs::write(account.paths.theme_store().active_path(), b"broken").unwrap();
    super::tests::notify(cx, &view);
    visible(cx, Role::Heading, "Your saved appearance cannot be read");
    assert!(card(cx, "Solid").is_none());
    click_control(cx, Role::Button, "Reset appearance");
    assert_eq!(account.shows().theme_id, "nullkeel-dark");
    assert_eq!(card(cx, "Signal Feather"), Some(Toggled::True));
}

#[gpui::test]
fn a_search_without_a_match_says_where_it_looked_and_offers_the_rest(cx: &mut TestAppContext) {
    let (_account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    click_control(cx, Role::RadioButton, "Generated wallpapers");
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    cx.run_until_parked();
    assert!(told(cx, Role::Status, "No generated wallpapers match “harbor”."));
    click_control(cx, Role::Button, "Look in all wallpapers");
    assert!(card(cx, "Harbor East").is_some());
    focused(cx, Role::RadioButton, "All wallpapers");
    keypress(cx, "ctrl-f");
    cx.simulate_input(" nowhere");
    cx.run_until_parked();
    assert!(told(cx, Role::Status, "No wallpapers match “harbor nowhere”."));
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Look in all wallpapers")
            .is_none()
    );
}

#[gpui::test]
fn undo_never_moves_the_other_buttons(cx: &mut TestAppContext) {
    let (_account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let place = |cx: &mut VisualTestContext, name: &str| {
        let tree = assert_window_tree(cx);
        tree.find(Role::Button, name)
            .unwrap_or_else(|| panic!("{name}"))
            .bounds
            .unwrap()
    };
    for width in [316., 420., 620., 760., 980., 1500., 2600.] {
        resize(cx, width, 4000.);
        let before = place(cx, "Create theme from wallpaper");
        for name in ["Harbor East", "Gradient"] {
            picks(cx, name);
            let bounds = place(cx, "Create theme from wallpaper");
            assert_eq!((bounds.x0, bounds.y0), (before.x0, before.y0), "{name} at {width}");
            place(cx, "Undo the last change");
        }
        picks(cx, "Signal Feather");
    }
}

struct Studio {
    listener: UnixListener,
    status: fn() -> Value,
}

impl Studio {
    fn answers(
        &self,
        picture: Option<Vec<u8>>,
    ) -> (
        thread::JoinHandle<Value>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let listener = self.listener.try_clone().unwrap();
        let status = self.status;
        let (asked, waiting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || {
            let mut peer = fixture::status(&listener, &status()).unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            let request = peer.read_frame_before::<Value>(until).unwrap();
            asked.send(()).unwrap();
            if let Some(picture) = picture {
                released.recv_timeout(Duration::from_secs(20)).unwrap();
                let made = fixture::generated(&request, &picture, 32, 18).unwrap();
                peer.write_frame_before(&made, until).unwrap();
                request
            } else {
                peer.read_frame_before::<Value>(until).unwrap()
            }
        });
        (peer, waiting, release)
    }
}

async fn ready_to_generate(cx: &mut TestAppContext) -> (Account, Entity<Settings>, Studio, &mut VisualTestContext) {
    let mut listener = None;
    let (account, view, cx) = Account::open(cx, |dir, paths| {
        add_harbor(paths);
        let bound = lever(dir, paths);
        listener = Some(bound.try_clone().unwrap());
        thread::spawn(move || drop(fixture::status(&bound, &fixture::provider())));
    });
    offered(&view, cx).await;
    let studio = Studio {
        listener: listener.unwrap(),
        status: fixture::provider,
    };
    (account, view, studio, cx)
}

async fn finished(view: &Entity<Settings>, cx: &mut VisualTestContext) {
    cx.condition(view, |this, _| !this.pages.wallpapers.generating()).await;
    cx.run_until_parked();
}

const SENDS: &str = "Sends your description and six colors of the theme to coast-1 at Studio Images (example.org).";

#[gpui::test]
async fn a_finished_picture_never_takes_over_what_the_person_does_meanwhile(cx: &mut TestAppContext) {
    let (account, view, studio, cx) = ready_to_generate(cx).await;
    let bytes = fs::read(account.picture("Made.png", [25, 146, 184])).unwrap();
    let (peer, asked, release) = studio.answers(Some(bytes.clone()));
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    keypress(cx, "enter");
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    cx.run_until_parked();
    release.send(()).unwrap();
    peer.join().unwrap();
    finished(&view, cx).await;
    assert!(card(cx, "Harbor East").is_some() && card(cx, "Dunes").is_none());
    focused(cx, Role::TextInput, "Search wallpapers");
    assert!(told(cx, Role::Status, "Your wallpaper is ready."));
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").is_none());
    click_control(cx, Role::Button, "Show it");
    focused(cx, Role::RadioButton, "Wallpaper: Dunes");
    assert!(card(cx, "Harbor East").is_none());
    assert!(!told(cx, Role::Status, "Your wallpaper is ready."));

    click_control(cx, Role::TextInput, PROMPT);
    let (peer, asked, release) = studio.answers(Some([&bytes[..], b"again"].concat()));
    keypress(cx, "enter");
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    keypress(cx, "end");
    cx.simulate_input(" and a camel");
    release.send(()).unwrap();
    peer.join().unwrap();
    finished(&view, cx).await;
    focused(cx, Role::TextInput, PROMPT);
    let words = assert_window_tree(cx)
        .find(Role::TextInput, PROMPT)
        .unwrap()
        .value
        .clone();
    assert_eq!(words.as_deref(), Some("Dunes and a camel"));
}

#[gpui::test]
async fn the_words_stay_for_the_next_try_and_are_replaced_by_typing(cx: &mut TestAppContext) {
    let (account, view, studio, cx) = ready_to_generate(cx).await;
    let bytes = fs::read(account.picture("Made.png", [25, 146, 184])).unwrap();
    let (peer, asked, release) = studio.answers(Some(bytes));
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    keypress(cx, "enter");
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    release.send(()).unwrap();
    peer.join().unwrap();
    finished(&view, cx).await;
    focused(cx, Role::RadioButton, "Wallpaper: Dunes");
    let words = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .find(Role::TextInput, PROMPT)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(words(cx).as_deref(), Some("Dunes"));
    let in_prompt = |cx: &mut VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        report
            .find(Role::TextInput, PROMPT)
            .is_some_and(|field| field.id == tree.focus)
    };
    for _ in 0..12 {
        if !in_prompt(cx) {
            keypress(cx, "shift-tab");
        }
    }
    focused(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Pines");
    cx.run_until_parked();
    assert_eq!(words(cx).as_deref(), Some("Pines"));
}

#[gpui::test]
async fn a_failed_request_keeps_naming_who_receives_the_next_one(cx: &mut TestAppContext) {
    let (_account, view, studio, cx) = ready_to_generate(cx).await;
    let listener = studio.listener.try_clone().unwrap();
    let peer = thread::spawn(move || {
        let mut peer = fixture::status(&listener, &fixture::provider()).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        peer.read_frame_before::<Value>(until).unwrap();
    });
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    keypress(cx, "enter");
    peer.join().unwrap();
    finished(&view, cx).await;
    let tree = assert_window_tree(cx);
    let failure = tree.controls.iter().find(|node| node.role == Role::Alert);
    assert!(failure.is_some_and(|node| !node.name.is_empty()));
    assert!(tree.find(Role::Status, SENDS).is_some());
    cx.simulate_input(" at night");
    cx.run_until_parked();
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|node| node.role == Role::Alert)
    );
}

#[gpui::test]
async fn closing_on_either_page_stops_the_request_and_saves_the_choice_first(cx: &mut TestAppContext) {
    let (account, view, studio, cx) = ready_to_generate(cx).await;
    let (peer, asked, _release) = studio.answers(None);
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    keypress(cx, "enter");
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    view.update_in(cx, |this, w, cx| {
        this.select_page(PageId::Appearance, w, cx);
        this.pages.wallpapers.appearance.use_theme("nullkeel-light", cx);
    });
    assert!(cx.read(|cx| view.read(cx).pages.wallpapers.generating()));
    assert!(!closes(&view, cx), "the choice and the request end first");
    let cancel = peer.join().unwrap();
    assert_eq!(cancel["op"], "cancel-capability");
    finished(&view, cx).await;
    assert_eq!(account.shows().theme_id, "nullkeel-light");
    assert!(closes(&view, cx), "nothing holds the window once the request ended");
}

#[gpui::test]
fn closing_waits_for_images_that_are_still_copied_and_says_which_one_was_not(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    let sea = account.picture("Sea.png", [9, 80, 120]);
    let missing = account.dir.path().join("missing.png");
    for (file, page) in [
        (&sea, PageId::Wallpapers),
        (&missing, PageId::Wallpapers),
        (&missing, PageId::Appearance),
    ] {
        view.update_in(cx, |this, w, cx| {
            this.select_page(page, w, cx);
            this.pages.wallpapers.add(vec![file.clone()], cx);
        });
        view.update_in(cx, |this, w, cx| this.select_page(PageId::About, w, cx));
        assert!(!view.update_in(cx, Settings::request_window_close));
        cx.run_until_parked();
        assert_eq!(account.own(), ["Sea.png"]);
        if *file == missing {
            assert!(told(cx, Role::Status, "missing.png was not added."));
            assert_eq!(cx.read(|cx| view.read(cx).page), page);
        }
        assert!(closes(&view, cx));
    }
}

#[gpui::test]
async fn undo_in_a_text_field_leaves_the_desktop(cx: &mut TestAppContext) {
    let (account, _, _studio, cx) = ready_to_generate(cx).await;
    picks(cx, "Gradient");
    for field in [PROMPT, "Search wallpapers"] {
        click_control(cx, Role::TextInput, field);
        cx.simulate_input("sol");
        keypress(cx, "ctrl-z");
        assert_eq!(
            account.shows().wallpaper_choice.as_deref(),
            Some("@gradient"),
            "{field}"
        );
    }
}

#[gpui::test]
async fn a_refused_request_is_told_in_its_own_words(cx: &mut TestAppContext) {
    let (_account, view, studio, cx) = ready_to_generate(cx).await;
    click_control(cx, Role::TextInput, PROMPT);
    cx.simulate_input("Dunes");
    let work = "Sends your description and six colors of the theme to gemini-4-neon through Work.";
    type Offer = fn() -> Value;
    let requests: [(&str, &str, Offer, Offer, &str); 2] = [
        (
            "cancelled",
            "Image generation cancelled. Nothing was saved.",
            fixture::provider,
            fixture::harness,
            work,
        ),
        (
            "refused",
            "The image generator is not the one you were shown. Check who receives the prompt, then try again.",
            fixture::harness,
            fixture::provider,
            SENDS,
        ),
    ];
    for (code, told, offered, next, sends) in requests {
        let listener = studio.listener.try_clone().unwrap();
        let peer = thread::spawn(move || {
            let mut peer = fixture::status(&listener, &offered()).unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            peer.read_frame_before::<Value>(until).unwrap();
            let reply = json!({"reply":"error","code":code,"message":"private details"});
            peer.write_frame_before(&reply, until).unwrap();
            drop(fixture::status(&listener, &next()));
        });
        keypress(cx, "enter");
        finished(&view, cx).await;
        let tree = assert_window_tree(cx);
        let failure = tree.controls.iter().find(|node| node.role == Role::Alert);
        assert_eq!(failure.map(|node| node.name.as_str()), Some(told));
        peer.join().unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while assert_window_tree(cx).find(Role::Status, sends).is_none() {
            assert!(Instant::now() < until, "the page names who receives the next request");
            thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn the_adjustments_stand_in_two_columns_or_fold_at_every_width_and_text_size(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    let mut folded = [0, 0];
    for text in [11, 13, 16, 20] {
        set(
            &account.paths,
            PreferenceEdits {
                text_size: TextSize::new(text),
                ..Default::default()
            },
        );
        super::tests::notify(cx, &view);
        for width in (840..1400).step_by(4) {
            resize(cx, width as f32, 900.);
            let tree = assert_window_tree(cx);
            let folds = tree.find(Role::Button, "Adjust").is_some();
            folded[usize::from(folds)] += 1;
            if folds {
                continue;
            }
            let middle = |role, name| {
                let bounds = tree.find(role, name).unwrap().bounds.unwrap();
                f64::midpoint(bounds.y0, bounds.y1)
            };
            for (left, right) in [
                (middle(Role::RadioButton, "Fill"), middle(Role::Switch, "Tint to theme")),
                (
                    middle(Role::Slider, "Dim"),
                    middle(Role::Switch, "Keep across theme changes"),
                ),
            ] {
                assert!((left - right).abs() < 4., "{width}, text {text}: {left} beside {right}");
            }
        }
    }
    assert!(folded.into_iter().all(|times| times > 10), "{folded:?}");
}

#[gpui::test]
fn the_sample_places_every_picture_as_large_as_the_desktop_does(cx: &mut TestAppContext) {
    use crowbar_theme::wallpaper::Placement;
    let (account, _, cx) = Account::open_drawn(cx, true, |_, paths| {
        let store = paths.theme_store();
        let builtin = store.wallpaper_path(crowbar_theme::preferences::Wallpaper::SignalFeather);
        fs::create_dir_all(builtin.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(1672, 941, image::Rgb([9, 80, 120]))
            .save(builtin)
            .unwrap();
    });
    let placed = |cx: &mut VisualTestContext, size: (u32, u32), fit: Fit| {
        let display = cx.update(|window, cx| {
            let size = window.display(cx).and_then(|display| display.physical_size());
            size.map_or(1920., |size| size.width.0 as f32)
        });
        let Placement { width, height, .. } = fit.place((size.0 as f32, size.1 as f32), (display, display * 9. / 16.));
        let until = Instant::now() + Duration::from_secs(20);
        let shown = loop {
            cx.run_until_parked();
            if let Some(shown) = cx.debug_bounds("Placed picture") {
                break shown;
            }
            assert!(Instant::now() < until, "no sample of {size:?}");
            thread::sleep(Duration::from_millis(5));
        };
        let sample = 300. / display;
        let across = f32::from(shown.size.width) / (width * sample);
        let down = f32::from(shown.size.height) / (height * sample);
        let near = 0.93..1.07;
        assert!(
            near.contains(&across) && near.contains(&down),
            "{size:?} {fit:?}: {shown:?}"
        );
    };
    resize(cx, 1452., 900.);
    for (name, size) in [
        (None, (1672, 941)),
        (Some("Tall.png"), (300, 2500)),
        (Some("Huge.png"), (5000, 2000)),
    ] {
        if let Some(name) = name {
            let path = account.dir.path().join(name);
            image::RgbImage::from_pixel(size.0, size.1, image::Rgb([200, 90, 30]))
                .save(&path)
                .unwrap();
            drop_files(cx, vec![path]);
            click_control(cx, Role::RadioButton, "Fill");
            picks(cx, name.trim_end_matches(".png"));
        }
        for fit in [Fit::Center, Fit::Fit] {
            click_control(cx, Role::RadioButton, fit.label());
            placed(cx, size, fit);
        }
    }
}

fn with_many_pictures(cx: &mut TestAppContext) -> (Account, &mut VisualTestContext) {
    let (account, _, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
        fs::create_dir_all(paths.pictures_dir()).unwrap();
        for shade in 0..40_u8 {
            image::RgbImage::from_pixel(32, 18, image::Rgb([shade, 9, 9]))
                .save(paths.pictures_dir().join(format!("Old {shade:02}.png")))
                .unwrap();
        }
    });
    (account, cx)
}

#[gpui::test]
fn an_added_picture_has_the_keyboard_wherever_it_was_before(cx: &mut TestAppContext) {
    let (account, cx) = with_many_pictures(cx);
    let searched: &[&str] = &["ctrl-f", "h", "a", "r", "b", "o", "r"];
    let places: [(&[&str], Role, &str); 4] = [
        (&["ctrl-f", "enter"], Role::RadioButton, "Wallpaper: Signal Feather"),
        (&["ctrl-f"], Role::TextInput, "Search wallpapers"),
        (&[searched, &["tab"]].concat(), Role::Button, "Clear search"),
        (&["ctrl-f", "shift-tab"], Role::RadioButton, "All wallpapers"),
    ];
    let mut shade = 100;
    for (keys, role, name) in places {
        for picked in [false, true] {
            click_control(cx, Role::RadioButton, "All wallpapers");
            for key in keys {
                keypress(cx, key);
            }
            focused(cx, role, name);
            shade += 1;
            let new = account.picture(&format!("New {shade}.png"), [9, 80, shade]);
            if picked {
                keypress(cx, "ctrl-o");
                cx.simulate_path_prompt_response(|_| Some(vec![new]));
                cx.run_until_parked();
            } else {
                drop_files(cx, vec![new]);
            }
            focused(cx, Role::RadioButton, &format!("Wallpaper: New {shade}"));
            visible(cx, Role::RadioButton, &format!("Wallpaper: New {shade}"));
        }
    }
}

#[gpui::test]
fn removing_a_picture_leaves_the_keyboard_on_the_next_one(cx: &mut TestAppContext) {
    let (_account, cx) = with_many_pictures(cx);
    click_control(cx, Role::RadioButton, "My images");
    let report = assert_window_tree(cx);
    let cards = report
        .controls
        .iter()
        .filter(|control| control.role == Role::RadioButton);
    let names: Vec<_> = cards
        .map(|card| card.name.clone())
        .filter(|name| name.starts_with("Wallpaper: Old"))
        .collect();
    click_control(cx, Role::RadioButton, &names[2]);
    keypress(cx, "right");
    focused(cx, Role::RadioButton, &names[3]);
    keypress(cx, "delete");
    click_control(cx, Role::Button, "Move to Trash");
    assert!(assert_window_tree(cx).find(Role::RadioButton, &names[3]).is_none());
    focused(cx, Role::RadioButton, &names[4]);
}

fn go(cx: &mut VisualTestContext, view: &Entity<Settings>, page: PageId) {
    view.update_in(cx, |this, w, cx| this.select_page(page, w, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn a_change_on_one_page_is_shown_and_undone_on_the_other(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let undo = "Undo the last change";
    picks(cx, "Harbor East");
    let place = |cx: &mut VisualTestContext| assert_window_tree(cx).find(Role::Button, undo).unwrap().bounds;
    let before = place(cx);
    go(cx, &view, PageId::Appearance);
    assert_eq!(card(cx, "Harbor East"), Some(Toggled::True), "it leads the theme's own");
    assert_eq!(place(cx), before, "Undo stays where it was");
    click_control(cx, Role::Button, undo);
    assert_eq!(card(cx, "Harbor East"), None);
    go(cx, &view, PageId::Wallpapers);
    assert_eq!(card(cx, "Signal Feather"), Some(Toggled::True));

    let kept = |cx: &mut VisualTestContext| {
        let tree = assert_window_tree(cx);
        tree.find(Role::Switch, "Keep across theme changes").unwrap().toggled
    };
    click_control(cx, Role::Switch, "Keep across theme changes");
    go(cx, &view, PageId::Appearance);
    picks(cx, "Nightwatch");
    go(cx, &view, PageId::Wallpapers);
    assert_eq!(card(cx, "Nightwatch"), Some(Toggled::True));
    assert_eq!(
        kept(cx),
        Some(Toggled::False),
        "the row on Appearance follows the theme"
    );
    keypress(cx, "ctrl-z");
    assert_eq!(kept(cx), Some(Toggled::True));
    assert!(account.shows().wallpaper_pinned);
}

#[gpui::test]
fn the_links_on_appearance_lead_to_their_part_of_the_page_and_back_to_the_same_place(cx: &mut TestAppContext) {
    let (_account, view, cx) = Account::open(cx, |_, _| ());
    go(cx, &view, PageId::Appearance);
    resize(cx, 1000., 600.);
    let scrolled = point(px(0.), px(-40.));
    let scroll = |view: &Entity<Settings>, cx: &mut VisualTestContext| {
        cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.offset())
    };
    view.update(cx, |this, cx| {
        this.pages.wallpapers.appearance.scroll.set_offset(scrolled);
        cx.notify();
    });
    cx.run_until_parked();
    for (link, role, holder) in [
        ("All wallpapers", Role::RadioButton, "Wallpaper: Signal Feather"),
        ("Generate wallpaper", Role::Button, "Check again"),
    ] {
        click_control(cx, Role::Button, link);
        focused(cx, role, holder);
        let tree = assert_window_tree(cx);
        let scale = f64::from(cx.update(|window, _| window.scale_factor()));
        let top = |role, name| tree.find(role, name).unwrap().bounds.map(|bounds| bounds.y0 / scale);
        if link == "All wallpapers" {
            let toolbar = top(Role::TextInput, "Search wallpapers").unwrap();
            assert!(
                (40. ..140.).contains(&toolbar),
                "the gallery starts the page: {toolbar}"
            );
        } else {
            visible(cx, Role::Heading, "Wallpaper: Signal Feather");
        }
        go(cx, &view, PageId::Appearance);
        assert_eq!(scroll(&view, cx), scrolled);
    }
}

#[gpui::test]
fn all_wallpapers_puts_the_keyboard_in_the_gallery_also_for_a_picture_it_does_not_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (shown, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &shown, (1, 1), 1, 1, &[42; 4]).unwrap();
    cx.executor().allow_parking();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new_at_page(paths, backends, PageId::Appearance, w, cx));
    for (width, height) in [(1200., 900.), (620., 500.)] {
        resize(cx, width, height);
        click_control(cx, Role::Button, "All wallpapers");
        focused(cx, Role::RadioButton, "Wallpaper: Solid");
        visible(cx, Role::RadioButton, "Wallpaper: Solid");
        go(cx, &view, PageId::Appearance);
    }
}

#[gpui::test]
async fn generate_wallpaper_on_appearance_puts_the_keyboard_in_the_prompt(cx: &mut TestAppContext) {
    let (_account, view, studio, cx) = ready_to_generate(cx).await;
    go(cx, &view, PageId::Appearance);
    let peer = thread::spawn(move || drop(fixture::status(&studio.listener, &fixture::provider())));
    click_control(cx, Role::Button, "Generate wallpaper");
    peer.join().unwrap();
    offered(&view, cx).await;
    focused(cx, Role::TextInput, PROMPT);
}

#[gpui::test]
fn undo_takes_back_the_last_change_of_whichever_of_the_three_places_made_it(cx: &mut TestAppContext) {
    use crowbar_theme::style::Density;
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    let dim = |cx: &mut VisualTestContext| {
        let tree = assert_window_tree(cx);
        tree.find(Role::Slider, "Dim").unwrap().value.clone().unwrap()
    };
    picks(cx, "Harbor East");
    let harbor = account.shows();
    click_control(cx, Role::RadioButton, "Fill");
    keypress(cx, "tab");
    focused(cx, Role::Slider, "Dim");
    keypress(cx, "right");
    assert_eq!(account.shows(), harbor, "the step of Dim still waits");

    go(cx, &view, PageId::Appearance);
    let dimmed = account.shows();
    assert_eq!(dimmed.wallpaper_adjustments.dim.percent(), 5, "leaving saves it");
    keypress(cx, "ctrl-shift-i");
    click_control(cx, Role::RadioButton, "Density: Compact");
    let compact = account.shows();
    assert_eq!(compact.revision, dimmed.revision + 1);
    assert_eq!(compact.visuals.density, Density::Compact);
    assert_eq!(compact.wallpaper_adjustments, dimmed.wallpaper_adjustments);

    go(cx, &view, PageId::Wallpapers);
    click_control(cx, Role::Button, "Undo the last change");
    let back = account.shows();
    assert_eq!(back.visuals.density, dimmed.visuals.density);
    assert_eq!(
        (back.wallpaper_choice, dim(cx).as_str()),
        (harbor.wallpaper_choice, "5%")
    );
    click_control(cx, Role::Switch, "Tint to theme");

    go(cx, &view, PageId::Appearance);
    keypress(cx, "ctrl-shift-t");
    keypress(cx, "ctrl-z");
    let untinted = account.shows();
    assert!(!untinted.wallpaper_adjustments.tint);
    assert_eq!(untinted.wallpaper_adjustments.dim.percent(), 5);

    click_control(cx, Role::Tab, "Themes");
    super::tests::search_theme(cx, "nord");
    assert_eq!(account.shows().theme_id, "nord");
    go(cx, &view, PageId::Wallpapers);
    keypress(cx, "ctrl-z");
    assert_eq!(account.shows().theme_id, "nullkeel-dark");
    assert_eq!(card(cx, "Harbor East"), Some(Toggled::True));
}

#[gpui::test]
fn the_sample_beside_style_and_text_shows_the_wallpaper_as_the_desktop_does(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open_drawn(cx, true, |_, _| ());
    let dimmed = |fill: &gpui::Background| fill.as_solid().is_some_and(|fill| (fill.a - 0.4).abs() < 0.01);
    let style = |cx: &mut VisualTestContext| {
        go(cx, &view, PageId::Appearance);
        keypress(cx, "ctrl-shift-i");
    };
    let layers = |cx: &mut VisualTestContext| {
        let sample = cx.debug_bounds("Desktop sample").unwrap();
        cx.update(|window, _| {
            let whole = sample.size.scale(window.scale_factor());
            let quads = window.painted_quads();
            quads
                .iter()
                .filter(|quad| quad.bounds.size == whole)
                .map(|quad| quad.background)
                .collect::<Vec<_>>()
        })
    };
    style(cx);
    assert!(!layers(cx).iter().any(&dimmed), "nothing is dimmed yet");
    go(cx, &view, PageId::Wallpapers);
    picks(cx, "Gradient");
    style(cx);
    let gradients = |fills: &[gpui::Background]| fills.iter().filter(|fill| fill.as_solid().is_none()).count();
    assert!(gradients(&layers(cx)) > 0);
    assert!(cx.debug_bounds("Piece of the wallpaper").is_none());

    go(cx, &view, PageId::Wallpapers);
    drop_files(cx, vec![account.picture("Sea.png", [9, 80, 120])]);
    picks(cx, "Sea");
    click_control(cx, Role::RadioButton, "Center");
    keypress(cx, "tab");
    for _ in 0..8 {
        keypress(cx, "right");
    }
    style(cx);
    let until = Instant::now() + Duration::from_secs(20);
    while cx.debug_bounds("Piece of the wallpaper").is_none() {
        assert!(Instant::now() < until, "the picture never came");
        thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
    let shown = layers(cx);
    assert_eq!(gradients(&shown), 0);
    assert!(shown.iter().any(dimmed));
}

#[gpui::test]
fn the_keyboard_goes_to_the_way_back_from_every_place_when_the_record_breaks(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    let record = account.paths.theme_store().active_path();
    let places: [(PageId, &str, Role, &str); 3] = [
        (PageId::Wallpapers, "ctrl-f", Role::TextInput, "Search wallpapers"),
        (PageId::Appearance, "ctrl-shift-i", Role::RadioButton, "Style: Crowbar"),
        (PageId::Appearance, "ctrl-f", Role::TextInput, "Search themes"),
    ];
    picks(cx, "Solid");
    let saved = fs::read(&record).unwrap();
    for (page, key, role, name) in places {
        go(cx, &view, page);
        keypress(cx, key);
        focused(cx, role, name);
        fs::write(&record, b"broken").unwrap();
        super::tests::notify(cx, &view);
        focused(cx, Role::Button, "Reset appearance");
        fs::write(&record, &saved).unwrap();
        super::tests::notify(cx, &view);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Reset appearance").is_none());
        cx.update(|window, cx| assert!(window.focused(cx).is_some()));
    }
}

#[gpui::test]
fn a_picture_that_two_themes_share_is_chosen_as_the_one_of_the_theme_that_undo_brought_back(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        apply_theme(paths, "nullkeel-dark", None);
        apply_theme(paths, "nord", None);
    });
    keypress(cx, "ctrl-z");
    assert_eq!(account.shows().theme_id, "nullkeel-dark");
    picks(cx, "Quiet Signal");
    let own = Some("nullkeel-dark/quiet-signal.png".to_owned());
    assert_eq!(account.shows().wallpaper_choice, own);
    go(cx, &view, PageId::Appearance);
    let tree = assert_window_tree(cx);
    let named = |control: &&crowbar_ui::TreeControl| control.name == "Wallpaper: Quiet Signal";
    assert_eq!(tree.controls.iter().filter(named).count(), 1);
    search_theme(cx, "nord");
    search_theme(cx, "nullkeel dark");
    assert_eq!(account.shows().wallpaper_choice, own);
}
