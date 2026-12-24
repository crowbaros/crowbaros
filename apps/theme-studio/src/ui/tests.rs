// SPDX-License-Identifier: MIT
mod colors;
mod export;
mod generation;
mod imports;
mod install;
mod wallpapers;
use super::{Root, Studio, StudioControl, init};
use crowbar_theme::ThemeStore;
use gpui::{AppContext, Focusable, TestAppContext, VisualTestContext};

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn open(studio: &gpui::Entity<Studio>, cx: &mut VisualTestContext, id: &str) {
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.library.show(false, Some(id));
            s.browse(w, cx);
            assert_eq!(s.library.current(), StudioControl::Row(id.into()));
        });
    });
    keys(cx, "enter");
}

fn compact(cx: &mut TestAppContext, store: ThemeStore) -> (gpui::Entity<Studio>, &mut VisualTestContext) {
    use crowbar_theme::typography::Weight;
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(large_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    keys(cx, "f11");
    cx.simulate_resize(gpui::size(gpui::px(213.), gpui::px(133.)));
    (studio, cx)
}

#[gpui::test]
fn choosing_artwork_is_cancellable_and_preserves_the_palette_on_failure(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let first = dir.path().join("Sea glass.png");
    let second = dir.path().join("Warm sand.png");
    let invalid = dir.path().join("Document.txt");
    std::fs::write(&invalid, "text").unwrap();
    for (path, color) in [(&first, [20, 176, 200]), (&second, [192, 120, 60])] {
        image::RgbImage::from_pixel(10, 5, image::Rgb(color))
            .save(path)
            .unwrap();
    }
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), None, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-o");
    assert!(!cx.did_prompt_for_paths());
    cx.simulate_keystrokes("ctrl-o ctrl-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        None
    });
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.busy && !s.error && !s.guard.is_dirty());
        assert!(s.design.is_none());
    });
    cx.simulate_keystrokes("ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![first.clone()]));
    cx.run_until_parked();
    let revision = cx.update(|w, cx| {
        let s = studio.read(cx);
        assert_eq!(s.previews.len(), 1);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(
            s.design
                .as_ref()
                .unwrap()
                .samples()
                .iter()
                .map(|c| c.rgb())
                .collect::<Vec<_>>(),
            [0x14b0c8]
        );
        s.guard.revision()
    });
    for (keys, answer) in [
        ("ctrl-shift-o", None),
        ("ctrl-o", Some(vec![invalid])),
        ("ctrl-shift-o", Some(vec![first.clone()])),
    ] {
        cx.simulate_keystrokes(keys);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| answer);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(!s.busy && s.guard.is_dirty());
            assert_eq!(s.previews.len(), 1);
            assert_eq!(
                s.design
                    .as_ref()
                    .unwrap()
                    .samples()
                    .iter()
                    .map(|c| c.rgb())
                    .collect::<Vec<_>>(),
                [0x14b0c8]
            );
            assert_eq!(s.guard.revision(), revision);
        });
    }
    cx.simulate_keystrokes("ctrl-shift-o");
    cx.simulate_path_prompt_response(|_| Some(vec![second.clone()]));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.previews.len(), 2);
        assert_eq!(
            s.design
                .as_ref()
                .unwrap()
                .samples()
                .iter()
                .map(|c| c.rgb())
                .collect::<Vec<_>>(),
            [0x14b0c8]
        );
        assert!(!s.error && !s.busy);
    });
    cx.simulate_keystrokes("ctrl-q ctrl-o");
    assert!(!cx.did_prompt_for_paths());
    cx.update(|_, cx| assert!(studio.read(cx).guard.confirming_close));
    cx.simulate_keystrokes("escape ctrl-s");
    cx.update(|_, cx| assert!(studio.read(cx).error));
    cx.simulate_keystrokes("f o a m");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.error && !s.message.contains("before saving"), "{}", s.message);
    });
    std::fs::copy(&second, &first).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && s.error && !s.busy);
        assert_eq!(s.name.read(cx).value().as_str(), "foam");
        assert!(s.message.contains("changed"), "{}", s.message);
    });
    assert!(!store.active_path().exists());
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| s.execute(super::Action::Show(0), w, cx));
    });
    image::RgbImage::from_pixel(10, 5, image::Rgb([19, 27, 112]))
        .save(&first)
        .unwrap();
    cx.simulate_keystrokes("ctrl-o");
    cx.simulate_path_prompt_response(|_| Some(vec![first]));
    cx.run_until_parked();
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| s.execute(super::Action::Show(1), w, cx));
    });
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.guard.is_dirty() && !s.error, "{}", s.message);
    });
    assert!(!store.active_path().exists());
    let theme = store.get_theme("foam").unwrap();
    assert_eq!(theme.backgrounds, ["warm-sand.png", "sea-glass-2.png"]);
    cx.update(|_, cx| {
        let s = studio.read(cx);
        let theme = s.design.as_ref().unwrap();
        assert_eq!(theme.selected(), Some(0));
        assert_eq!(theme.pictures()[0].name(), "warm-sand.png");
    });
    keys(cx, "ctrl-shift-a");
    let active = store.load_active();
    assert_eq!(active.theme_id, "foam");
    assert_eq!(active.background.as_deref(), Some("warm-sand.png"));
    cx.simulate_keystrokes("ctrl-l");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && !s.message.starts_with("Applied"), "{}", s.message);
    });
}

#[gpui::test]
fn the_current_library_row_survives_a_smaller_window(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), None, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.simulate_resize(size(px(1000.), px(710.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-b end");
    cx.run_until_parked();
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index, s.library.rows().len() - 1);
        let list = &s.library.scroll;
        let child = list.bounds_for_item(s.library.index).unwrap();
        assert!(child.bottom() + list.offset().y <= list.bounds().bottom());
    });
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index, 0);
        assert!(!s.guard.is_dirty() && !s.busy);
    });
}

#[gpui::test]
fn keyboard_focus_reaches_every_wallpaper_and_stays_in_the_close_prompt(cx: &mut TestAppContext) {
    use super::StudioControl;
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), None, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    for i in 0..6 {
        let path = dir.path().join(format!("Dune {i}.png"));
        image::RgbImage::from_pixel(10, 5, image::Rgb([12, i, 82]))
            .save(&path)
            .unwrap();
        cx.simulate_keystrokes(if i == 0 { "ctrl-o" } else { "ctrl-shift-o" });
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        cx.run_until_parked();
    }
    for i in 0..6 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert_eq!(s.design.as_ref().unwrap().selected(), Some(5));
            assert!(s.controls.get(&StudioControl::Wallpaper(i)).unwrap().is_focused(w));
            let strip = &s.artwork_scroll;
            let tile = strip.bounds_for_item(i).unwrap();
            assert!(tile.left() + strip.offset().x >= strip.bounds().left());
            assert!(tile.right() + strip.offset().x <= strip.bounds().right());
        });
    }
    cx.simulate_keystrokes("shift-tab enter ctrl-q");
    for key in ["shift-tab", "tab", "tab", "tab"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert_eq!(s.design.as_ref().unwrap().selected(), Some(4));
            assert!(s.guard.confirming_close);
            assert!(
                [StudioControl::KeepEditing, StudioControl::DiscardClose]
                    .iter()
                    .any(|key| s.controls.get(key).unwrap().is_focused(w))
            );
        });
    }
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert!(s.guard.is_dirty() && !s.guard.confirming_close);
    });
}

#[gpui::test]
fn the_editor_names_selected_controls_and_warns_when_the_preview_needs_help(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let path = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&path)
        .unwrap();
    let mut private = crowbar_theme::builtin::nullkeel_dark().colors;
    private.text = private.canvas;
    private.accent = 0x14b0c8;
    store
        .save_custom_theme("Fixture", private.clone(), crowbar_theme::Appearance::Dark, &[path])
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    open(&studio, cx, "fixture");
    let notice = "Contrast adjusted";
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Status, notice).is_some());
    for (name, selected) in [
        ("Dark", true),
        ("Light", false),
        ("Accent #14b0c8", true),
        ("dune.png", true),
        ("Open Fixture", true),
    ] {
        let control = report.find(Role::Button, name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(
            control.toggled,
            Some(if selected { Toggled::True } else { Toggled::False }),
            "{name}"
        );
    }
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            assert_eq!(s.design.as_ref().unwrap().colors(), private);
            let sample = s.preview_palette();
            assert!(crowbar_theme::contrast_ratio(sample.text, sample.canvas) >= 4.5);
            s.execute(super::Action::Review, w, cx);
        });
    });
    cx.run_until_parked();
    let review = assert_window_tree(cx);
    assert!(review.find(Role::Button, "Back to editor").is_some());
    assert!(
        review
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("below target"))
    );
    for theme in crowbar_theme::builtin_themes() {
        keys(cx, "right");
        cx.update(|w, cx| {
            let sheet = studio.read(cx).review.as_ref().unwrap();
            assert!(sheet.title().contains(&theme.name));
            let surface = gpui::rgb(theme.colors.surface).into();
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.background.as_solid() == Some(surface) && q.bounds.size.width.0 > 200.),
                "{}",
                theme.name
            );
        });
    }
    keys(cx, "escape");
    assert!(assert_window_tree(cx).find(Role::Status, notice).is_some());
}

#[gpui::test]
fn a_deleted_shipped_theme_waits_in_hidden_themes_until_it_is_restored(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    let themes = assert_window_tree(cx);
    themes.assert_visible(Role::Heading, "Themes");
    for button in ["Install theme…", "Refresh library", "Choose image…", "Start blank"] {
        assert!(!themes.assert_visible(Role::Button, button).disabled);
    }
    assert!(themes.find(Role::Button, "Hidden themes (1)").is_none());
    open(&studio, cx, "nord");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
        assert!(!s.guard.is_dirty());
    });
    press(&studio, cx, StudioControl::Delete);
    assert!(assert_window_tree(cx).find(Role::Group, "Delete “Nord”?").is_some());
    keys(cx, "enter");
    assert!(!store.library_theme("nord").unwrap().hidden);
    press(&studio, cx, StudioControl::Delete);
    keys(cx, "tab enter");
    assert!(store.library_theme("nord").unwrap().hidden);
    cx.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    let tree = assert_window_tree(cx);
    tree.assert_visible(Role::Status, "Deleted “Nord”.");
    assert!(tree.find(Role::Button, "Open Nord").is_none());
    click(cx, "Hidden themes (1)");
    let hidden = assert_window_tree(cx);
    hidden.assert_visible(Role::Heading, "Hidden themes");
    assert!(hidden.assert_visible(Role::Button, "Restore Nord").focused);
    keys(cx, "escape");
    assert_window_tree(cx).assert_visible(Role::Heading, "Themes");
    click(cx, "Hidden themes (1)");
    keys(cx, "enter");
    assert!(!store.library_theme("nord").unwrap().hidden);
    let tree = assert_window_tree(cx);
    assert!(tree.assert_visible(Role::Button, "Open Nord").focused);
    tree.assert_visible(Role::Status, "Restored “Nord”.");
    assert!(tree.find(Role::Button, "Hidden themes (1)").is_none());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_shipped_theme_is_edited_in_place_and_reset_to_the_original(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let original = store.get_theme("nord").unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "nord");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Reset to original…")
            .is_none()
    );
    keys(cx, "ctrl-3");
    cx.update(|_, cx| assert!(studio.read(cx).guard.is_dirty()));
    keys(cx, "ctrl-1");
    cx.update(|_, cx| assert!(!studio.read(cx).guard.is_dirty()));
    keys(cx, "ctrl-3 ctrl-s");
    let edited = store.library_theme("nord").unwrap();
    assert!(edited.modified);
    assert_ne!(edited.theme.colors, original.colors);
    assert_eq!(edited.theme.name, original.name);
    assert!(store.saved_appearance().unwrap().is_none());
    let tree = assert_window_tree(cx);
    tree.assert_visible(Role::Status, "Saved. Desktop unchanged.");
    assert_eq!(
        tree.assert_visible(Role::Button, "Open Nord").value.as_deref(),
        Some("Dark · Edited")
    );
    keys(cx, "ctrl-4");
    press(&studio, cx, StudioControl::Reset);
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Reset “Nord” to the original?")
            .is_some()
    );
    keys(cx, "enter");
    cx.update(|_, cx| assert!(studio.read(cx).guard.is_dirty()));
    press(&studio, cx, StudioControl::Reset);
    keys(cx, "tab enter");
    assert!(!store.library_theme("nord").unwrap().modified);
    assert_eq!(store.get_theme("nord").unwrap(), original);
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.guard.is_dirty() && !s.superseded() && !s.error);
        assert_eq!(s.design.as_ref().unwrap().colors(), original.colors);
        assert_eq!(s.message, "“Nord” is back to the original.");
    });
}

#[gpui::test]
fn a_counterpart_starts_a_new_theme_and_never_drops_unsaved_edits(cx: &mut TestAppContext) {
    use crowbar_theme::Appearance;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let nord = store.get_theme("nord").unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "nord");
    keys(cx, "ctrl-3");
    press(&studio, cx, StudioControl::Counterpart);
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && s.message.contains("Save this theme"), "{}", s.message);
        assert_eq!(s.design.as_ref().unwrap().id(), Some("nord"));
    });
    keys(cx, "ctrl-1");
    press(&studio, cx, StudioControl::Counterpart);
    cx.update(|w, cx| {
        let s = studio.read(cx);
        let theme = s.design.as_ref().unwrap();
        assert!(theme.id().is_none() && s.guard.is_dirty());
        assert_eq!(theme.appearance, Appearance::Light);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.name.read(cx).value().as_str(), theme.name);
    });
    keys(cx, "d a y ctrl-s");
    assert_eq!(store.get_theme("day").unwrap().appearance, Appearance::Light);
    assert_eq!(store.get_theme("nord").unwrap(), nord);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_launch_opens_the_named_theme_or_says_why_it_cannot(cx: &mut TestAppContext) {
    use crate::Open;
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, w) = launched(cx, store.clone(), Some(Open::Theme("nullkeel-black".into())));
    let name = w.update(|window, cx| {
        let s = studio.read(cx);
        let theme = s.design.as_ref().unwrap();
        assert_eq!(theme.id(), Some("nullkeel-black"));
        assert!(!s.guard.is_dirty() && !s.error);
        assert!(
            s.controls
                .get(&StudioControl::Row("nullkeel-black".into()))
                .unwrap()
                .is_focused(window)
        );
        theme.name.clone()
    });
    assert_window_tree(w).assert_visible(Role::Button, &format!("Open {name}"));
    let version = store.get_theme("nord").unwrap().version();
    crowbar_actions::appearance::library::delete_theme(&(&store).into(), "nord", &version).unwrap();
    for (id, reason) in [("gone", "Theme not found."), ("nord", "was deleted")] {
        let (studio, w) = launched(w, store.clone(), Some(Open::Theme(id.into())));
        w.update(|_, cx| {
            let s = studio.read(cx);
            assert!(
                s.design.is_none() && s.error && s.message.contains(reason),
                "{}",
                s.message
            );
            assert!(!s.library.is_empty());
        });
    }
}

#[gpui::test]
fn applying_shows_the_saved_theme_and_keeps_a_pinned_picture(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{self, AppearanceChange, AppearancePaths, PersonalPicture, WallpaperChange};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let photo = dir.path().join("photo.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&photo)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    let message = |cx: &mut VisualTestContext| cx.update(|_, cx| studio.read(cx).message.clone());
    keys(cx, "ctrl-n ctrl-2 ctrl-shift-a");
    assert_eq!(message(cx), "Name your theme before saving.");
    assert!(store.saved_appearance().unwrap().is_none());
    keys(cx, "b a y ctrl-shift-a");
    assert_eq!(message(cx), "Applied “bay”. Undo it in Studio Settings.");
    let saved = store.saved_appearance().unwrap().unwrap();
    assert!(saved.is_theme(&store.get_theme("bay").unwrap()));
    keys(cx, "ctrl-shift-a");
    assert_eq!(message(cx), "“bay” is already on the desktop.");
    assert_eq!(store.saved_appearance().unwrap().unwrap().revision(), saved.revision());
    keys(cx, "ctrl-3 ctrl-s");
    assert_eq!(message(cx), "Saved. Apply to update the desktop.");
    assert_eq!(store.saved_appearance().unwrap().unwrap(), saved);
    let pin = AppearanceChange {
        wallpaper: Some(WallpaperChange::Personal(PersonalPicture::read(&photo).unwrap())),
        ..Default::default()
    };
    appearance::apply(&paths, &pin).unwrap();
    keys(cx, "ctrl-shift-a");
    assert_eq!(message(cx), "Applied “bay”. Your pinned picture stays.");
    let shown = store.saved_appearance().unwrap().unwrap();
    assert!(shown.wallpaper_pinned() && shown.shows_edition(&store.get_theme("bay").unwrap()));
}

#[gpui::test]
fn a_theme_saved_while_the_desktop_refuses_stays_saved_and_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let picture = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&picture)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(picture));
    keys(cx, "b a y ctrl-s");
    let before = store.get_theme("bay").unwrap();
    std::fs::write(store.user_themes_dir().join("bay/backgrounds/dune.png"), "text").unwrap();
    keys(cx, "ctrl-3 ctrl-shift-a");
    assert_ne!(store.get_theme("bay").unwrap().colors, before.colors);
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.guard.is_dirty() && s.error);
        assert!(
            s.message.starts_with("Saved, but the desktop did not change."),
            "{}",
            s.message
        );
    });
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn the_close_question_names_its_choices_at_both_footer_widths(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (_, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n ctrl-2 ctrl-s");
    let error = assert_window_tree(cx);
    error.assert_visible(Role::Status, "Name your theme before saving.");
    assert!(error.assert_visible(Role::TextInput, "Name your theme").focused);
    cx.simulate_input("Sand");
    let question = "Discard unsaved changes?";
    for width in [960., 440.] {
        cx.simulate_resize(size(px(width), px(620.)));
        cx.simulate_keystrokes("ctrl-q");
        let confirm = assert_window_tree(cx);
        confirm.assert_visible(Role::AlertDialog, question);
        assert!(confirm.assert_visible(Role::Button, "Keep editing").focused);
        assert!(!confirm.assert_visible(Role::Button, "Discard & close").disabled);
        assert!(confirm.assert_visible(Role::TextInput, "Name your theme").disabled);
        confirm.assert_visible(Role::Button, "Keep editing").click(cx);
        let back = assert_window_tree(cx);
        assert!(back.find(Role::AlertDialog, question).is_none());
        let name = back.assert_visible(Role::TextInput, "Name your theme");
        assert_eq!(name.value.as_deref(), Some("Sand"));
        assert!(!name.disabled);
    }
}

#[gpui::test]
fn a_blank_theme_can_be_saved_and_reopened_without_applying_it(cx: &mut TestAppContext) {
    use crowbar_theme::Appearance;
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled, px, size};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Start blank").is_some());
    keys(cx, "ctrl-n space s a i l space ctrl-2 ctrl-l");
    let report = assert_window_tree(cx);
    assert_eq!(report.find(Role::Button, "Muted").unwrap().toggled, Some(Toggled::True));
    assert_eq!(report.find(Role::Button, "Light").unwrap().toggled, Some(Toggled::True));
    assert!(!report.find(Role::Button, "Save").unwrap().disabled);
    let colors = cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors());
    keys(cx, "ctrl-s");
    let saved = store.get_theme("sail").unwrap();
    assert_eq!((saved.name.as_str(), saved.appearance), ("sail", Appearance::Light));
    assert_eq!(saved.colors, colors);
    assert!(saved.backgrounds.is_empty());
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Save").unwrap().disabled);
    assert!(!report.find(Role::Button, "Apply").unwrap().disabled);
    let field = report.find(Role::TextInput, "Name your theme").unwrap();
    assert_eq!(field.value.as_deref(), Some("sail"));
    keys(cx, "ctrl-n");
    cx.update(|_, cx| assert!(studio.read(cx).design.as_ref().unwrap().id().is_none()));
    open(&studio, cx, "sail");
    cx.update(|_, cx| {
        let theme = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(theme.id(), Some("sail"));
        assert_eq!(theme.colors(), colors);
        assert_eq!(theme.appearance, Appearance::Light);
    });
    assert!(store.saved_appearance().unwrap().is_none());
}

fn press(studio: &gpui::Entity<Studio>, cx: &mut VisualTestContext, control: StudioControl) {
    cx.update(|w, cx| studio.update(cx, |s, cx| s.controls.handle(control, cx).focus(w, cx)));
    keys(cx, "enter");
}

fn click(cx: &mut gpui::VisualTestContext, name: &str) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Modifiers, Role};

    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let button = tree
        .find(Role::Button, name)
        .unwrap_or_else(|| panic!("missing {name}"));
    let scale = cx.update(|w, _| w.scale_factor());
    let p = button.center_logical(scale).unwrap_or_else(|| panic!("hidden {name}"));
    cx.simulate_click(p, Modifiers::none());
    cx.run_until_parked();
}

pub(super) fn largest_text() -> crowbar_theme::typography::TextSize {
    crowbar_theme::typography::TextSize::STOPS[7]
}

pub(super) fn large_text() -> crowbar_theme::typography::TextSize {
    crowbar_theme::typography::TextSize::STOPS[4]
}

pub(super) fn window(
    cx: &mut TestAppContext,
    store: ThemeStore,
    picture: Option<std::path::PathBuf>,
) -> (gpui::Entity<Studio>, &mut gpui::VisualTestContext) {
    launched(cx, store, picture.map(crate::Open::Picture))
}

fn launched(
    cx: &mut TestAppContext,
    store: ThemeStore,
    first: Option<crate::Open>,
) -> (gpui::Entity<Studio>, &mut gpui::VisualTestContext) {
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), first, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(640.)));
    cx.run_until_parked();
    (studio.unwrap(), cx)
}

fn drop_at_editor(cx: &mut gpui::VisualTestContext, files: Vec<std::path::PathBuf>) {
    use gpui::{ExternalPaths, FileDropEvent, point, px};

    let position = point(px(454.), px(215.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(files.into_iter().collect()),
    });
    cx.run_until_parked();
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
}

#[gpui::test]
fn launch_drop_and_picker_produce_the_same_studies_and_errors_keep_the_design(cx: &mut TestAppContext) {
    use crowbar_theme::extract::Study;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let picture = dir.path().join("Cloud bank.png");
    let bad = dir.path().join("Unreadable.png");
    std::fs::write(&bad, "text").unwrap();
    image::RgbImage::from_fn(12, 4, |x, _| {
        image::Rgb(if x < 8 { [41, 152, 209] } else { [244, 105, 78] })
    })
    .save(&picture)
    .unwrap();
    cx.update(init);
    let expected = Study::ALL.map(|study| study.palette(0x2998d1, crowbar_theme::Appearance::Dark));
    for source in ["launch", "drop", "picker"] {
        let (studio, w) = window(cx, store.clone(), (source == "launch").then(|| picture.clone()));
        match source {
            "drop" => drop_at_editor(w, vec![picture.clone()]),
            "picker" => {
                w.simulate_keystrokes("ctrl-o");
                w.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
                w.run_until_parked();
            }
            _ => (),
        }
        for (keys, colors) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"].into_iter().zip(&expected) {
            w.simulate_keystrokes(keys);
            w.run_until_parked();
            w.update(|_, cx| {
                let s = studio.read(cx);
                assert!(s.guard.is_dirty() && !s.error, "{source} {}", s.message);
                let design = s.design.as_ref().unwrap();
                assert_eq!(design.samples()[1].rgb(), 0xf4694e);
                assert_eq!(design.colors(), *colors);
            });
        }
        w.simulate_keystrokes("c l o u d");
        let before = w.update(|_, cx| studio.read(cx).guard.revision());
        for invalid in [vec![bad.clone()], vec![picture.clone(), bad.clone()]] {
            drop_at_editor(w, invalid);
            w.update(|_, cx| {
                let s = studio.read(cx);
                assert!(s.error && !s.busy, "{}", s.message);
                assert_eq!(s.guard.revision(), before);
                assert_eq!(s.design.as_ref().unwrap().name, "cloud");
                assert_eq!(s.design.as_ref().unwrap().colors(), expected[3]);
            });
        }
        w.simulate_keystrokes("ctrl-q");
        drop_at_editor(w, vec![picture.clone()]);
        w.update(|_, cx| {
            let s = studio.read(cx);
            assert!(s.guard.confirming_close);
            assert_eq!(s.guard.revision(), before);
        });
    }
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn a_taken_name_is_refused_and_a_new_one_saves_without_changing_the_desktop(cx: &mut TestAppContext) {
    use crowbar_theme::extract::Study;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let nord = store.get_theme("nord").unwrap();
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    keys(w, "ctrl-n n o r d ctrl-3 ctrl-s");
    w.update(|window, cx| {
        let s = studio.read(cx);
        assert!(s.error && s.guard.is_dirty(), "{}", s.message);
        assert_eq!(s.message, "Name in use. Choose another.");
        assert_eq!(s.design.as_ref().unwrap().name, "nord");
        assert!(s.name.read(cx).focus_handle(cx).is_focused(window));
    });
    keys(w, "b a y ctrl-s");
    let saved = store.get_theme("bay").unwrap();
    assert_eq!(
        saved.colors,
        Study::Vivid.palette(0x49d7e8, crowbar_theme::Appearance::Dark)
    );
    keys(w, "ctrl-a n o r d ctrl-s");
    w.update(|_, cx| assert_eq!(studio.read(cx).message, "Name in use. Choose another."));
    assert_eq!(store.get_theme("bay").unwrap(), saved);
    keys(w, "c o v e ctrl-s");
    assert_eq!(store.get_theme("bay").unwrap().name, "cove");
    assert!(store.get_theme("cove").is_none());
    assert_eq!(store.get_theme("nord").unwrap(), nord);
    crowbar_actions::appearance::library::delete_theme(&(&store).into(), "nord", &nord.version()).unwrap();
    keys(w, "ctrl-r");
    keys(w, "ctrl-n n o r d ctrl-s");
    w.update(|_, cx| assert_eq!(studio.read(cx).message, "A hidden theme has this name."));
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn cancel_or_failed_replacement_keeps_unsaved_edits_and_discard_requires_a_choice(cx: &mut TestAppContext) {
    use crowbar_theme::extract::Study;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    keys(w, "ctrl-n b a y ctrl-s");
    keys(w, "ctrl-n c o v e ctrl-2");
    open(&studio, w, "bay");
    w.update(|_, cx| assert!(studio.read(cx).guard.confirming_close));
    w.simulate_keystrokes("escape");
    let edited = |s: &Studio| {
        assert!(s.guard.is_dirty() && !s.guard.confirming_close);
        let theme = s.design.as_ref().unwrap();
        assert_eq!(theme.name, "cove");
        assert_eq!(theme.study, Study::Muted);
    };
    w.update(|_, cx| edited(studio.read(cx)));
    let path = store.user_themes_dir().join("bay");
    let moved = dir.path().join("moved");
    std::fs::rename(&path, &moved).unwrap();
    open(&studio, w, "bay");
    keys(w, "tab enter");
    w.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && !s.busy, "{}", s.message);
        edited(s);
    });
    std::fs::rename(&moved, &path).unwrap();
    keys(w, "ctrl-r");
    open(&studio, w, "bay");
    keys(w, "tab enter");
    w.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.error && !s.guard.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn refresh_keeps_the_chosen_row_by_id_and_a_duplicate_leaves_the_original_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let add = |name: &str, source: &str| {
        let t = store.get_theme(source).unwrap();
        store.save_custom_theme(name, t.colors, t.appearance, &[]).unwrap()
    };
    let source = add("Seashell", "nord");
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    keys(w, "ctrl-d ctrl-b end");
    w.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    add("Ash", "nullkeel-dark");
    keys(w, "ctrl-r");
    w.update(|window, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.current(), StudioControl::Row("seashell".into()));
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(window));
    });
    keys(w, "enter");
    keys(w, "ctrl-3 ctrl-d");
    w.update(|_, cx| {
        let s = studio.read(cx);
        let theme = s.design.as_ref().unwrap();
        assert_eq!(theme.name, "Seashell copy");
        assert_ne!(theme.colors(), source.colors);
        assert!(s.guard.is_dirty() && theme.id().is_none());
    });
    keys(w, "s h o a l ctrl-1 ctrl-s");
    assert_eq!(store.get_theme("seashell").unwrap(), source);
    assert_eq!(store.get_theme("shoal").unwrap().colors, source.colors);
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn a_snapped_editor_shares_the_window_with_the_library_on_demand(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled, px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_resize(size(px(640.), px(650.)));
    cx.simulate_keystrokes("ctrl-n d r i f t ctrl-4");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Library").is_some());
    assert!(report.find(Role::Button, "Refresh library").is_none());
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for name in ["Choose image…", "Natural", "Monochrome", "Add image…", "Save", "Apply"] {
        let rect = report.find(Role::Button, name).unwrap().bounds.unwrap();
        assert!(rect.x0 >= 4. * scale && rect.x1 <= 636. * scale, "{name} {rect:?}");
    }
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Back to editor").is_some());
    assert!(report.find(Role::Button, "Monochrome").is_none());
    assert!(report.find(Role::Button, "Apply").is_none());
    keys(cx, "end");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index + 1, s.library.rows().len());
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
    keys(cx, "escape");
    let report = assert_window_tree(cx);
    assert_eq!(
        report.find(Role::Button, "Monochrome").unwrap().toggled,
        Some(Toggled::True)
    );
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.name.read(cx).value().as_str(), "drift");
    });
    keys(cx, "ctrl-b ctrl-s");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Save").unwrap().disabled);
    assert!(store.get_theme("drift").is_some());
    keys(cx, "ctrl-b");
    assert!(assert_window_tree(cx).find(Role::Button, "Open drift").is_some());
    keys(cx, "enter");
    assert!(assert_window_tree(cx).find(Role::Button, "Back to editor").is_none());
    assert!(assert_window_tree(cx).find(Role::Button, "Apply").is_some());
    cx.simulate_resize(size(px(1000.), px(650.)));
    keys(cx, "ctrl-b");
    assert!(assert_window_tree(cx).find(Role::Button, "Open drift").is_some());
    cx.simulate_resize(size(px(640.), px(650.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Open drift").is_none());
    assert!(assert_window_tree(cx).find(Role::Button, "Apply").is_some());
    cx.update(|w, cx| assert!(studio.read(cx).name.read(cx).focus_handle(cx).is_focused(w)));
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn narrow_editors_scroll_to_focused_controls_and_keep_close_choices_visible(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let path = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&path)
        .unwrap();
    cx.update(init);
    let (_studio, cx) = window(cx, store, Some(path));
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [(427., 260.), (320., 200.), (213., 133.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let visible = |cx: &mut gpui::VisualTestContext, name: &str, min_width: f64| {
            let report = assert_window_tree(cx);
            let control = report
                .find(Role::Button, name)
                .unwrap_or_else(|| panic!("missing {name}"));
            let rect = control.bounds.unwrap_or_else(|| panic!("hidden {name} at {width}"));
            assert!(
                rect.width() >= min_width * scale && rect.height() >= 26. * scale,
                "{name} at {width} {rect:?}"
            );
            assert!(
                rect.y0 >= 0.
                    && rect.y1 <= f64::from(height) * scale
                    && rect.x0 >= 0.
                    && rect.x1 <= f64::from(width) * scale,
                "{name} at {width} {rect:?}"
            );
        };
        for (name, min_width) in [
            ("Dark", 48.),
            ("Light", 48.),
            ("Edit colors", 60.),
            ("Accent #14b0c8", 26.),
            ("Custom…", 58.),
            ("Natural", 100.),
            ("Muted", 100.),
            ("Vivid", 100.),
            ("Monochrome", 100.),
            ("Remove", 26.),
            ("Generate wallpaper", 26.),
            ("Add image…", 26.),
            ("dune.png", 100.),
            ("Agent artwork…", 26.),
            ("Save", 26.),
            ("Apply", 26.),
        ] {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            visible(cx, name, min_width);
        }
        cx.simulate_keystrokes("ctrl-q");
        cx.run_until_parked();
        visible(cx, "Keep editing", 60.);
        visible(cx, "Discard & close", 60.);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
}

#[gpui::test]
fn the_shortest_studio_offers_full_screen_without_losing_the_open_theme(cx: &mut TestAppContext) {
    use crowbar_theme::typography::Weight;
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(largest_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    cx.simulate_resize(size(px(209.), px(27.)));
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let full = tree.find(Role::Button, "Full screen").unwrap();
    let scale = cx.update(|w, _| w.scale_factor());
    assert!(full.bounds.unwrap().height() >= 22. * f64::from(scale));
    cx.simulate_click(full.center_logical(scale).unwrap(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.update(|w, _| w.is_fullscreen()));
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Exit full screen").is_some());
    cx.simulate_keystrokes("ctrl-n g a l e ctrl-3 f11");
    cx.run_until_parked();
    assert!(!cx.update(|w, _| w.is_fullscreen()));
    cx.simulate_resize(size(px(209.), px(27.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(w.is_fullscreen());
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.name.read(cx).value().as_str(), "gale");
        assert_eq!(s.design.as_ref().unwrap().study, super::Study::Vivid);
        assert!(s.guard.is_dirty());
    });
    cx.simulate_keystrokes("ctrl-q tab");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Discard & close").unwrap().bounds.is_some());
}

#[gpui::test]
fn compact_name_errors_fit_in_full_above_the_field_and_reselect_the_name(cx: &mut TestAppContext) {
    use crowbar_theme::typography::Weight;
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(large_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    cx.simulate_keystrokes("f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    cx.simulate_keystrokes("ctrl-n n o r d ctrl-s");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let bounds = tree
        .find(Role::Status, "Name in use. Choose another.")
        .unwrap()
        .bounds
        .unwrap();
    let save = tree.find(Role::Button, "Save").unwrap().bounds.unwrap();
    let two_lines = 2. * f64::from(large_text().scale(18.));
    assert!(bounds.x1 <= save.x0 && bounds.height() <= two_lines * scale);
    let text = cx.debug_bounds("Theme message").unwrap();
    assert!(
        f64::from(f32::from(text.size.height)) * scale <= bounds.height() + 1.,
        "{text:?} in {bounds:?}"
    );
    assert!(save.height() >= 30. * scale && save.y1 <= 133. * scale);
    let field = tree.find(Role::TextInput, "Name your theme").unwrap().bounds.unwrap();
    let view = cx.update(|_, cx| studio.read(cx).editor_scroll.bounds());
    assert!(
        field.height() >= 18. * scale
            && field.y0 >= f64::from(f32::from(view.top())) * scale
            && field.y1 <= f64::from(f32::from(view.bottom())) * scale,
        "{field:?} in {view:?}"
    );
    keys(cx, "s a i l ctrl-s");
    assert!(!assert_window_tree(cx).find(Role::Button, "Apply").unwrap().disabled);
    assert!(store.get_theme("sail").is_some());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_change_made_elsewhere_can_be_kept_beside_unsaved_edits(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        library::{open_theme, save_theme},
    };
    use crowbar_theme::{Appearance, extract::Study};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&picture)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(picture.clone()));
    keys(cx, "s a i l ctrl-s");
    std::fs::remove_file(picture).unwrap();
    cx.simulate_keystrokes("ctrl-3 ctrl-l");
    let mut other = open_theme(&paths, "sail").unwrap();
    other.study = Study::Muted;
    let picture = other.pictures()[0].preview().clone();
    other.remove(0).unwrap();
    save_theme(&paths, &other).unwrap();
    let saved = store.get_theme("sail").unwrap();
    keys(cx, "ctrl-s");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && s.error);
        let theme = s.design.as_ref().unwrap();
        assert_eq!(theme.study, Study::Vivid);
        assert_eq!(theme.appearance, Appearance::Light);
        assert_eq!(theme.id(), Some("sail"));
    });
    click(cx, "Edit a copy");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.design.as_ref().unwrap().id(), None);
        assert_eq!(s.name.read(cx).value().as_str(), "sail copy");
    });
    keys(cx, "g u s t ctrl-s");
    assert_eq!(store.get_theme("sail").unwrap(), saved);
    let copy = open_theme(&paths, "gust").unwrap();
    assert_eq!(copy.pictures().len(), 1);
    assert_eq!(copy.pictures()[0].preview(), &picture);
    assert_eq!(copy.colors(), Study::Vivid.palette(0x14b0c8, Appearance::Light));
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn deleting_a_personal_theme_asks_first_and_moves_a_desktop_that_shows_it(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let palette = crowbar_theme::builtin::nord().colors;
    let harbor = store
        .save_custom_theme("Harbor", palette, super::Appearance::Dark, &[])
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "harbor");
    keys(cx, "ctrl-shift-a");
    press(&studio, cx, StudioControl::Delete);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Delete “Harbor”?").is_some());
    tree.assert_visible(
        Role::Status,
        "Its colors and wallpapers are removed for good. The desktop changes to Nullkeel.",
    );
    assert!(tree.assert_visible(Role::Button, "Cancel").focused);
    keys(cx, "escape");
    assert_eq!(store.load_active().theme_id, "harbor");
    press(&studio, cx, StudioControl::Delete);
    std::fs::write(
        store.user_themes_dir().join("harbor/theme.json"),
        serde_json::to_vec(&crowbar_theme::Theme {
            author: "Someone else".into(),
            ..harbor
        })
        .unwrap(),
    )
    .unwrap();
    keys(cx, "tab enter");
    assert!(store.get_theme("harbor").is_some());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && s.message.contains("changed"), "{}", s.message);
    });
    keys(cx, "ctrl-r");
    press(&studio, cx, StudioControl::Delete);
    keys(cx, "tab enter");
    assert!(store.library_theme("harbor").is_none());
    assert_eq!(store.load_active().theme_id, "nullkeel-dark");
    let tree = assert_window_tree(cx);
    tree.assert_visible(Role::Status, "Deleted “Harbor”. The desktop now shows Nullkeel Dark.");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.design.is_none());
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
}

#[gpui::test]
fn deleting_the_applied_theme_names_an_app_it_could_not_update(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let palette = crowbar_theme::builtin::nord().colors;
    store
        .save_custom_theme("Harbor", palette, super::Appearance::Dark, &[])
        .unwrap();
    store.apply_theme("harbor", None).unwrap();
    let gtk = dir.path().join("config/gtk-3.0");
    std::fs::rename(&gtk, dir.path().join("moved")).unwrap();
    std::fs::write(gtk, "").unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "harbor");
    press(&studio, cx, StudioControl::Delete);
    keys(cx, "tab enter");
    assert!(store.library_theme("harbor").is_none());
    let shown = cx.update(|_, cx| studio.read(cx).message.clone());
    assert!(
        shown.contains("GTK 3") && shown.contains("crowbar appearance sync"),
        "{shown}"
    );
    assert_window_tree(cx).assert_visible(Role::Status, &shown);
}

#[gpui::test]
fn an_unedited_theme_follows_a_change_made_elsewhere(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        library::{WorkingTheme, save_theme},
    };
    use crowbar_theme::extract::Study;
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut theme = WorkingTheme::blank();
    theme.name = "Sail".into();
    let mut other = save_theme(&paths, &theme).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    other.name = "Gust".into();
    other.study = Study::Monochrome;
    let mut other = save_theme(&paths, &other).unwrap();
    open(&studio, cx, "sail");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Edit a copy").is_none());
    assert!(tree.find(Role::Button, "Open Gust").is_some());
    other.name = "Gale".into();
    let other = save_theme(&paths, &other).unwrap();
    keys(cx, "ctrl-r");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(!s.superseded() && !s.guard.is_dirty());
        assert_eq!(s.name.read(cx).value().as_str(), "Gale");
        assert_eq!(s.design.as_ref().unwrap().colors(), other.colors());
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
    keys(cx, "ctrl-3 ctrl-s");
    let saved = store.get_theme("sail").unwrap();
    assert_eq!(saved.name, "Gale");
    assert_eq!(
        saved.colors,
        Study::Vivid.palette(other.colors().accent, super::Appearance::Dark)
    );
}

#[gpui::test]
fn a_missing_theme_can_be_saved_as_a_copy_with_its_open_picture(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, library::open_theme};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Sun.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([235, 165, 26]))
        .save(&picture)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(picture.clone()));
    keys(cx, "b a y ctrl-s");
    let preview = open_theme(&paths, "bay").unwrap().pictures()[0].preview().clone();
    std::fs::remove_file(picture).unwrap();
    std::fs::remove_dir_all(store.user_themes_dir().join("bay")).unwrap();
    keys(cx, "ctrl-l ctrl-s");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && s.error);
        assert!(s.controls.get(&StudioControl::EditCopy).unwrap().is_focused(w));
    });
    keys(cx, "enter g u l f ctrl-s");
    let copy = open_theme(&paths, "gulf").unwrap();
    assert_eq!(copy.appearance, super::Appearance::Light);
    assert_eq!(copy.pictures()[0].preview(), &preview);
    assert!(store.get_theme("bay").is_none());
    assert!(store.saved_appearance().unwrap().is_none());
}

fn replace_open_theme(cx: &mut TestAppContext, edit: &str) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        library::{PictureUse, WorkingTheme, open_theme, save_theme},
    };

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Sky.png");
    let create = |color| {
        image::RgbImage::from_pixel(16, 9, image::Rgb(color))
            .save(&picture)
            .unwrap();
        let mut theme = WorkingTheme::blank();
        theme.name = "Sail".into();
        theme.picture(&paths, &picture, PictureUse::Study).unwrap();
        save_theme(&paths, &theme).unwrap()
    };
    let first = create([20, 176, 200]);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "sail");
    std::fs::remove_dir_all(store.user_themes_dir().join("sail")).unwrap();
    let second = create([230, 156, 44]);
    std::fs::remove_file(picture).unwrap();
    keys(cx, edit);
    let current = open_theme(&paths, "sail").unwrap();
    assert_eq!(current.version(), second.version());
    assert_eq!(current.pictures()[0].preview(), second.pictures()[0].preview());
    assert!(store.saved_appearance().unwrap().is_none());
    keys(cx, "ctrl-s");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.superseded() && s.error);
        assert!(s.controls.get(&StudioControl::EditCopy).unwrap().is_focused(w));
    });
    keys(cx, "enter g u s t ctrl-s");
    let copy = open_theme(&paths, "gust").unwrap();
    assert_eq!(copy.pictures()[0].preview(), first.pictures()[0].preview());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn saving_cannot_replace_a_theme_made_again_under_the_same_name(cx: &mut TestAppContext) {
    replace_open_theme(cx, "ctrl-3 ctrl-s");
}

#[gpui::test]
fn applying_cannot_show_a_theme_made_again_under_the_same_name(cx: &mut TestAppContext) {
    replace_open_theme(cx, "ctrl-3 ctrl-shift-a");
}

#[gpui::test]
fn refreshing_offers_a_copy_when_the_edited_theme_was_made_again(cx: &mut TestAppContext) {
    replace_open_theme(cx, "ctrl-3 ctrl-r");
}

#[gpui::test]
fn an_unreadable_theme_keeps_the_open_edits_until_it_can_be_read_again(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-n r e e f ctrl-s");
    let file = store.user_themes_dir().join("reef/theme.json");
    let original = fs::read(&file).unwrap();
    fs::write(&file, b"{}").unwrap();
    keys(cx, "ctrl-l ctrl-s");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Edit a copy").is_some());
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && s.error);
        assert!(s.controls.get(&StudioControl::EditCopy).unwrap().is_focused(w));
    });
    assert_eq!(fs::read(&file).unwrap(), b"{}");
    keys(cx, "ctrl-r");
    let tree = assert_window_tree(cx);
    let status = tree
        .find(Role::Status, "This theme changed elsewhere.")
        .unwrap()
        .bounds
        .unwrap();
    let text = cx.debug_bounds("Theme message").unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        f64::from(f32::from(text.bottom())) * scale <= status.y1 + 1.,
        "{text:?} in {status:?}"
    );
    fs::write(&file, original).unwrap();
    keys(cx, "ctrl-r");
    assert!(assert_window_tree(cx).find(Role::Button, "Save").is_some());
    keys(cx, "ctrl-s");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.guard.is_dirty() && !s.error, "{}", s.message);
    });
    assert_eq!(store.get_theme("reef").unwrap().appearance, super::Appearance::Light);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn the_editor_draws_its_text_at_the_persons_size_and_keeps_its_controls_apart(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-n g a l e");
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    for (width, height) in [(960_f32, 640_f32), (1280., 800.)] {
        cx.simulate_resize(size(px(width), px(height)));
        let mut widths = Vec::new();
        for text in [11, 13, 20] {
            let text_size = TextSize::new(text).unwrap();
            cx.update(|_, cx| {
                studio.update(cx, |s, cx| {
                    s.palette = s.palette.with_text_size(text_size);
                    crowbar_ui::sync_component_theme(s.palette, cx);
                    cx.notify();
                });
            });
            cx.run_until_parked();
            let at = format!("{width}x{height} at {text}px");
            let tree = assert_window_tree(cx);
            let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
            assert!(crossings.is_empty(), "{at}: {crossings:?}");
            for control in tree.controls.iter().filter(|c| !c.hidden) {
                if let Some(b) = control.bounds {
                    assert!(
                        b.x0 >= 0.
                            && b.y0 >= 0.
                            && b.x1 <= f64::from(width) * scale
                            && b.y1 <= f64::from(height) * scale,
                        "{at}: {} {b:?}",
                        control.name
                    );
                }
            }
            let bounds = |role, name: &str| tree.find(role, name).unwrap().bounds.unwrap();
            let status = bounds(Role::Status, "Unsaved changes");
            assert_eq!(status.height() / scale, f64::from(text_size.scale(18.)), "{at}");
            let accent = bounds(Role::Status, "Theme accent #8ee6f1");
            let line = f64::from(text_size.scale(12.) * std::f32::consts::GOLDEN_RATIO);
            assert!((accent.height() / scale - line).abs() <= 0.5, "{at}: {accent:?}");
            let save = bounds(Role::Button, "Save");
            assert!(
                save.height() / scale >= f64::from(text_size.scale(13.)),
                "{at}: {save:?}"
            );
            assert!(status.x1 <= save.x0, "{at}: {status:?} beside {save:?}");
            widths.push(save.width());
        }
        assert!(widths[0] < widths[1] && widths[1] < widths[2], "{width}: {widths:?}");
    }
}
