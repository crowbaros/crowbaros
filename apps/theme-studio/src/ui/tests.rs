// SPDX-License-Identifier: MIT
mod artwork;
mod colors;
mod compare;
mod export;
mod generation;
mod imports;
mod install;
mod suggestions;
mod wallpapers;
use super::{Root, Studio, init};
use crowbar_theme::ThemeStore;
use gpui::{AppContext, Focusable, TestAppContext};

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
        assert!(!s.busy && !s.error && !s.draft.is_dirty());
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
        s.draft.revision()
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
            assert!(!s.busy && s.draft.is_dirty());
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
            assert_eq!(s.draft.revision(), revision);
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
    cx.update(|_, cx| assert!(studio.read(cx).draft.confirming_close));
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
        assert!(s.draft.is_dirty() && s.error && !s.busy);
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
        assert!(!s.draft.is_dirty() && !s.error, "{}", s.message);
    });
    assert!(store.get_theme("foam").is_none());
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(
            s.naming_theme && s.theme_name.read(cx).focus_handle(cx).is_focused(w),
            "prompt {} · {}",
            s.naming_theme,
            s.message
        );
        assert_eq!(s.theme_name.read(cx).value().as_str(), "foam");
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(!s.naming_theme && !s.error, "{}", s.message);
        let row = super::StudioControl::Row(super::Section::Themes, "foam".into());
        assert!(s.controls.get(&row).unwrap().is_focused(w), "{}", s.message);
    });
    cx.simulate_keystrokes("enter tab tab");
    cx.run_until_parked();
    assert!(!store.active_path().exists());
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.controls.get(&super::StudioControl::Apply).unwrap().is_focused(w));
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let active = store.load_active();
    assert_eq!(active.theme_id, "foam");
    assert_eq!(active.background.as_deref(), Some("warm-sand.png"));
    let theme = store.get_theme("foam").unwrap();
    assert_eq!(theme.backgrounds, ["warm-sand.png", "sea-glass.png"]);
    cx.simulate_keystrokes("ctrl-l");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(
            s.draft.is_dirty() && !s.message.starts_with("Saved and applied"),
            "{}",
            s.message
        );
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
    cx.simulate_keystrokes("ctrl-shift-b end");
    cx.run_until_parked();
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index, s.library.themes.len() - 1);
        let list = &s.library.scroll;
        let child = list.bounds_for_item(s.library.index).unwrap();
        assert!(child.bottom() + list.offset().y <= list.bounds().bottom());
    });
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index, 0);
        assert!(!s.draft.is_dirty() && !s.busy);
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
            assert!(s.draft.confirming_close);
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
        assert!(s.draft.is_dirty() && !s.draft.confirming_close);
    });
}

#[gpui::test]
fn the_editor_names_selected_controls_and_warns_when_a_private_preview_needs_help(cx: &mut TestAppContext) {
    use crowbar_theme::accessibility::ContrastMode;
    use crowbar_ui::{UiPalette, assert_window_tree};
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
    let paths = crowbar_actions::appearance::AppearancePaths::from(&store);
    crowbar_actions::appearance::save_custom_theme(
        &paths,
        "Fixture",
        private.clone(),
        crowbar_theme::Appearance::Dark,
        &[path],
        false,
    )
    .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.simulate_keystrokes("ctrl-shift-b end ctrl-d");
    cx.run_until_parked();
    for (mode, notice) in [
        (ContrastMode::Standard, "Contrast adjusted"),
        (ContrastMode::High, "High contrast"),
    ] {
        cx.update(|_, cx| {
            studio.update(cx, |s, cx| {
                s.palette = UiPalette {
                    contrast: mode,
                    ..UiPalette::default()
                };
                cx.notify();
            });
        });
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Status, notice).is_some(), "{notice}");
        for (name, selected) in [
            ("Dark", true),
            ("Light", false),
            ("Accent #14b0c8", true),
            ("dune.png", true),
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
        if mode == ContrastMode::High {
            for theme in crowbar_theme::builtin_themes() {
                cx.simulate_keystrokes("right");
                cx.run_until_parked();
                cx.update(|w, cx| {
                    let sheet = studio.read(cx).review.as_ref().unwrap();
                    assert!(sheet.title().contains(&theme.name));
                    let surface = crowbar_theme::ThemeColors::high_contrast(theme.appearance, false).surface;
                    assert!(
                        w.painted_quads().iter().any(|q| {
                            q.background.as_solid() == Some(gpui::rgb(surface).into()) && q.bounds.size.width.0 > 200.
                        }),
                        "{}",
                        theme.name
                    );
                });
            }
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, notice).is_some());
    }
}

#[gpui::test]
fn empty_drafts_explain_the_selected_library_section(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (_, cx) = window(cx, store, None);
    let themes = assert_window_tree(cx);
    assert_eq!(
        themes.assert_visible(Role::Button, "Themes").toggled,
        Some(Toggled::True)
    );
    for button in ["Install theme…", "Refresh library", "Choose image…", "Start blank"] {
        assert!(!themes.assert_visible(Role::Button, button).disabled);
    }
    themes.assert_visible(Role::Button, "Drafts").click(cx);
    let notice = "Your saved drafts will appear here.";
    let drafts = assert_window_tree(cx);
    drafts.assert_visible(Role::Status, notice);
    assert_eq!(
        drafts.assert_visible(Role::Button, "Drafts").toggled,
        Some(Toggled::True)
    );
    assert_eq!(
        drafts.assert_visible(Role::Button, "Themes").toggled,
        Some(Toggled::False)
    );
    cx.simulate_keystrokes("ctrl-shift-b");
    assert!(assert_window_tree(cx).find(Role::Status, notice).is_none());
    cx.simulate_keystrokes("ctrl-b");
    assert_window_tree(cx).assert_visible(Role::Status, notice);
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
    error.assert_visible(Role::Status, "Name your draft before saving.");
    assert!(error.assert_visible(Role::TextInput, "Name your draft").focused);
    cx.simulate_input("Sand");
    let question = "Discard unsaved changes?";
    for width in [960., 440.] {
        cx.simulate_resize(size(px(width), px(620.)));
        cx.simulate_keystrokes("ctrl-q");
        let confirm = assert_window_tree(cx);
        confirm.assert_visible(Role::AlertDialog, question);
        assert!(confirm.assert_visible(Role::Button, "Keep editing").focused);
        assert!(!confirm.assert_visible(Role::Button, "Discard & close").disabled);
        assert!(confirm.assert_visible(Role::TextInput, "Name your draft").disabled);
        confirm.assert_visible(Role::Button, "Keep editing").click(cx);
        let back = assert_window_tree(cx);
        assert!(back.find(Role::AlertDialog, question).is_none());
        let name = back.assert_visible(Role::TextInput, "Name your draft");
        assert_eq!(name.value.as_deref(), Some("Sand"));
        assert!(!name.disabled);
    }
}

#[gpui::test]
fn a_blank_draft_can_be_saved_reopened_and_added_to_the_catalog_without_applying_it(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, drafts::open_draft};
    use crowbar_theme::{Appearance, extract::Study};
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled, px, size};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), None, w, cx));
        Root::new(view, w, cx)
    });
    cx.simulate_resize(size(px(780.), px(520.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Start blank").is_some());
    cx.simulate_keystrokes("ctrl-n space s a i l space ctrl-2 ctrl-l");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert_eq!(report.find(Role::Button, "Muted").unwrap().toggled, Some(Toggled::True));
    assert_eq!(report.find(Role::Button, "Light").unwrap().toggled, Some(Toggled::True));
    assert!(report.find(Role::Button, "Save draft").is_some());
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let saved = open_draft(&paths, "sail").unwrap();
    assert_eq!(saved.name, "sail");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Save as new theme…").is_some());
    assert_eq!(
        report
            .find(Role::TextInput, "Name your draft")
            .unwrap()
            .value
            .as_deref(),
        Some("sail")
    );
    assert_eq!(saved.study, Study::Muted);
    assert_eq!(saved.variant, Appearance::Light);
    assert!(saved.pictures().is_empty());
    assert!(store.get_theme("sail").is_none());
    cx.simulate_keystrokes("ctrl-n ctrl-b home enter");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert_eq!(report.find(Role::Button, "Muted").unwrap().toggled, Some(Toggled::True));
    assert!(report.find(Role::Button, "Save as new theme…").is_some());
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Save theme").is_some());
    let naming = assert_window_tree(cx);
    naming.assert_visible(Role::Dialog, "New theme name");
    let field = naming.assert_visible(Role::TextInput, "Name your theme");
    assert!(field.focused && !field.disabled);
    assert_eq!(field.value.as_deref(), Some("sail"));
    assert!(!naming.assert_visible(Role::Button, "Cancel").disabled);
    assert!(!naming.assert_visible(Role::Button, "Save theme").disabled);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(store.get_theme("sail").unwrap().colors, saved.colors());
    assert!(store.saved_appearance().unwrap().is_none());
    assert_eq!(open_draft(&paths, "sail").unwrap().revision(), 1);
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
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new((&store).into(), picture, w, cx));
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
                assert!(s.draft.is_dirty() && !s.error, "{source} {}", s.message);
                let design = s.design.as_ref().unwrap();
                assert_eq!(design.samples()[1].rgb(), 0xf4694e);
                assert_eq!(design.colors(), *colors);
            });
        }
        w.simulate_keystrokes("c l o u d");
        let before = w.update(|_, cx| studio.read(cx).draft.revision());
        for invalid in [vec![bad.clone()], vec![picture.clone(), bad.clone()]] {
            drop_at_editor(w, invalid);
            w.update(|_, cx| {
                let s = studio.read(cx);
                assert!(s.error && !s.busy, "{}", s.message);
                assert_eq!(s.draft.revision(), before);
                assert_eq!(s.design.as_ref().unwrap().name, "cloud");
                assert_eq!(s.design.as_ref().unwrap().colors(), expected[3]);
            });
        }
        w.simulate_keystrokes("ctrl-q");
        drop_at_editor(w, vec![picture.clone()]);
        w.update(|_, cx| {
            let s = studio.read(cx);
            assert!(s.draft.confirming_close);
            assert_eq!(s.draft.revision(), before);
        });
    }
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn collision_retry_and_cancel_never_change_the_saved_design_or_desktop(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, drafts::open_draft};
    use crowbar_theme::extract::Study;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let nord = store.get_theme("nord").unwrap();
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    w.simulate_keystrokes("ctrl-n n o r d ctrl-3 ctrl-s");
    w.run_until_parked();
    w.update(|_, cx| {
        let s = studio.read(cx);
        assert!(
            s.error && s.draft.is_dirty() && s.message.contains("already used"),
            "{}",
            s.message
        );
        assert_eq!(s.design.as_ref().unwrap().name, "nord");
    });
    w.simulate_keystrokes("ctrl-a b a y ctrl-s");
    w.run_until_parked();
    let saved = open_draft(&paths, "bay").unwrap();
    assert_eq!(saved.study, Study::Vivid);
    w.simulate_keystrokes("ctrl-shift-s escape");
    w.run_until_parked();
    w.update(|_, cx| assert!(!studio.read(cx).naming_theme));
    assert!(store.get_theme("bay").is_none());
    w.simulate_keystrokes("ctrl-shift-s n o r d enter");
    w.run_until_parked();
    w.update(|window, cx| {
        let s = studio.read(cx);
        assert!(
            s.naming_theme && s.error && s.message.contains("already used"),
            "{}",
            s.message
        );
        assert!(s.theme_name.read(cx).focus_handle(cx).is_focused(window));
    });
    w.simulate_keystrokes("c o v e enter");
    w.run_until_parked();
    assert_eq!(store.get_theme("cove").unwrap().colors, saved.colors());
    assert_eq!(store.get_theme("nord").unwrap(), nord);
    assert_eq!(open_draft(&paths, "bay").unwrap().revision(), 1);
    let (again, w) = window(cx, store.clone(), None);
    w.simulate_keystrokes("ctrl-b enter");
    w.run_until_parked();
    w.update(|_, cx| {
        let s = again.read(cx);
        assert!(!s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().id(), Some("bay"));
        assert_eq!(s.design.as_ref().unwrap().colors(), saved.colors());
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn cancel_or_failed_replacement_keeps_unsaved_edits_and_discard_requires_a_choice(cx: &mut TestAppContext) {
    use crowbar_theme::extract::Study;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    w.simulate_keystrokes("ctrl-n b a y ctrl-s");
    w.run_until_parked();
    w.simulate_keystrokes("ctrl-n c o v e ctrl-2 ctrl-b enter");
    w.run_until_parked();
    w.update(|_, cx| assert!(studio.read(cx).draft.confirming_close));
    w.simulate_keystrokes("escape");
    let edited = |s: &Studio| {
        assert!(s.draft.is_dirty() && !s.draft.confirming_close);
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.name, "cove");
        assert_eq!(draft.study, Study::Muted);
    };
    w.update(|_, cx| edited(studio.read(cx)));
    let path = dir.path().join("config/theme-drafts/bay");
    let moved = dir.path().join("moved");
    std::fs::rename(&path, &moved).unwrap();
    w.simulate_keystrokes("ctrl-b enter tab enter");
    w.run_until_parked();
    w.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && !s.busy, "{}", s.message);
        edited(s);
    });
    std::fs::rename(&moved, &path).unwrap();
    w.simulate_keystrokes("ctrl-b enter tab enter");
    w.run_until_parked();
    w.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.error && !s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn refresh_preserves_the_selected_theme_by_id_and_duplicate_copies_it(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, save_custom_theme};
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let add = |name: &str, source: &str| {
        let t = store.get_theme(source).unwrap();
        save_custom_theme(&paths, name, t.colors, t.appearance, &[], false).unwrap()
    };
    let source = add("Seashell", "nord");
    cx.update(init);
    let (studio, w) = window(cx, store.clone(), None);
    w.simulate_keystrokes("ctrl-shift-b end");
    w.run_until_parked();
    add("Ash", "nullkeel-dark");
    w.simulate_keystrokes("ctrl-r");
    w.run_until_parked();
    w.simulate_keystrokes("ctrl-d");
    w.run_until_parked();
    w.update(|_, cx| {
        let s = studio.read(cx);
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.name, "Seashell copy");
        assert_eq!(draft.colors(), source.colors);
        assert!(s.draft.is_dirty());
    });
    w.simulate_keystrokes("s h o a l ctrl-4 ctrl-s");
    w.run_until_parked();
    assert_eq!(store.get_theme("seashell").unwrap(), source);
    assert!(store.get_theme("shoal").is_none());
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
    for name in [
        "Choose image…",
        "Paper",
        "Natural",
        "Monochrome",
        "Add image…",
        "Save draft",
    ] {
        let rect = report.find(Role::Button, name).unwrap().bounds.unwrap();
        assert!(rect.x0 >= 4. * scale && rect.x1 <= 636. * scale, "{name} {rect:?}");
    }
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Back to editor").is_some());
    assert!(report.find(Role::Button, "Monochrome").is_none());
    assert!(report.find(Role::Button, "Save draft").is_none());
    cx.simulate_keystrokes("ctrl-shift-b end");
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert_eq!(s.library.index + 1, s.library.themes.len());
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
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
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Save as new theme…")
            .is_some()
    );
    cx.simulate_keystrokes("ctrl-shift-s enter");
    cx.run_until_parked();
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Select drift").is_some());
    assert!(report.find(Role::Button, "Apply").is_some());
    assert!(store.saved_appearance().unwrap().is_none());
    cx.simulate_keystrokes("ctrl-d");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Save draft").is_some());
    cx.simulate_resize(size(px(1000.), px(650.)));
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Open draft drift").is_some());
    cx.simulate_resize(size(px(640.), px(650.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Open draft drift").is_some());
    cx.simulate_keystrokes("enter escape");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Save draft").is_some());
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
            ("Paper", 48.),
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
            ("Dune.png", 100.),
            ("Save draft", 26.),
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
fn the_shortest_studio_offers_full_screen_without_losing_the_draft(cx: &mut TestAppContext) {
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
        assert!(s.draft.is_dirty());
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
    let check = |cx: &mut gpui::VisualTestContext, draft: bool| {
        let tree = assert_window_tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let status = tree.find(Role::Status, "Name already used.").unwrap();
        let bounds = status.bounds.unwrap();
        if draft {
            let save = tree.find(Role::Button, "Save draft").unwrap().bounds.unwrap();
            let two_lines = 2. * f64::from(large_text().scale(18.));
            assert!(bounds.x1 <= save.x0 && bounds.height() <= two_lines * scale);
            assert!(save.height() >= 30. * scale && save.y1 <= 133. * scale);
            let field = tree.find(Role::TextInput, "Name your draft").unwrap().bounds.unwrap();
            let view = cx.update(|_, cx| studio.read(cx).editor_scroll.bounds());
            assert!(
                field.height() >= 18. * scale
                    && field.y0 >= f64::from(f32::from(view.top())) * scale
                    && field.y1 <= f64::from(f32::from(view.bottom())) * scale,
                "{field:?} in {view:?}"
            );
        } else {
            assert!(bounds.height() <= 24. * scale, "{bounds:?}");
        }
        assert!(bounds.height() >= 14. * scale, "{bounds:?}");
    };
    check(cx, true);
    cx.simulate_keystrokes("s a i l ctrl-s");
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Save as new theme…")
            .is_some()
    );
    cx.simulate_keystrokes("ctrl-shift-s n o r d enter");
    cx.run_until_parked();
    check(cx, false);
    cx.simulate_keystrokes("c o v e enter");
    cx.run_until_parked();
    assert!(store.get_theme("cove").is_some());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_newer_saved_revision_can_be_kept_beside_unsaved_edits(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        drafts::{open_draft, save_draft},
    };
    use crowbar_theme::extract::Study;
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Dune.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([20, 176, 200]))
        .save(&picture)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(picture.clone()));
    cx.simulate_keystrokes("s a i l ctrl-s");
    cx.run_until_parked();
    std::fs::remove_file(picture).unwrap();
    cx.simulate_keystrokes("ctrl-3 ctrl-l");
    let mut other = open_draft(&paths, "sail").unwrap();
    other.study = Study::Muted;
    let picture = other.pictures()[0].preview().clone();
    other.remove(0).unwrap();
    let saved = save_draft(&paths, &other).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let edit = tree.find(Role::Button, "Edit a copy").unwrap();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty() && s.error);
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.study, Study::Vivid);
        assert_eq!(draft.variant, super::Appearance::Light);
        assert_eq!(draft.id(), Some("sail"));
    });
    let scale = cx.update(|w, _| w.scale_factor());
    cx.simulate_click(edit.center_logical(scale).unwrap(), gpui::Modifiers::none());
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.design.as_ref().unwrap().id(), None);
        assert_eq!(s.name.read(cx).value().as_str(), "sail copy");
    });
    cx.simulate_keystrokes("g u s t ctrl-s");
    cx.run_until_parked();
    let original = open_draft(&paths, "sail").unwrap();
    assert_eq!(original.revision(), 2);
    assert_eq!(original.colors(), saved.colors());
    assert!(original.pictures().is_empty());
    let copy = open_draft(&paths, "gust").unwrap();
    assert_eq!(copy.pictures()[0].preview(), &picture);
    assert_eq!(copy.revision(), 1);
    assert_eq!(copy.pictures().len(), 1);
    assert_eq!(copy.variant, super::Appearance::Light);
    assert_eq!(copy.study, Study::Vivid);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn deletion_identifies_the_replacement_and_stops_when_the_desktop_changes(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, save_custom_theme};
    use crowbar_ui::assert_window_tree;
    use gpui::Role;
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let palette = crowbar_theme::builtin::nord().colors;
    save_custom_theme(&paths, "Harbor", palette, super::Appearance::Dark, &[], true).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-shift-b end");
    cx.run_until_parked();
    let open = |cx: &mut gpui::VisualTestContext| {
        let tree = assert_window_tree(cx);
        let button = tree.find(Role::Button, "Delete selected theme").unwrap();
        let scale = cx.update(|w, _| w.scale_factor());
        cx.simulate_click(button.center_logical(scale).unwrap(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    open(cx);
    let question = "Delete “Harbor” and its wallpapers? The desktop will use Nullkeel Dark.";
    assert!(assert_window_tree(cx).find(Role::Group, question).is_some());
    cx.update(|w, cx| {
        assert!(
            studio
                .read(cx)
                .controls
                .get(&super::StudioControl::CancelDecision)
                .unwrap()
                .is_focused(w)
        );
    });
    cx.simulate_keystrokes("escape");
    assert_eq!(store.load_active().theme_id, "harbor");
    open(cx);
    crowbaros_theme_studio::apply_theme(&store, "nullkeel-light", None).unwrap();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(store.load_active().theme_id, "nullkeel-light");
    assert!(store.get_theme("harbor").is_some());
    cx.update(|_, cx| assert!(studio.read(cx).error));
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Nothing deleted. Review the theme again.")
            .is_some()
    );
    open(cx);
    let question = "Delete “Harbor” and its copied wallpapers?";
    assert!(assert_window_tree(cx).find(Role::Group, question).is_some());
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(store.get_theme("harbor").is_none());
    assert_eq!(store.load_active().theme_id, "nullkeel-light");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(studio.read(cx).library.section, super::Section::Drafts));
}

#[gpui::test]
fn opening_a_newer_revision_refreshes_its_row_and_keeps_save_available(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        drafts::{Draft, open_draft, save_draft},
    };
    use crowbar_theme::extract::Study;
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut draft = Draft::blank();
    draft.name = "Sail".into();
    let mut other = save_draft(&paths, &draft).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    other.name = "Gust".into();
    other.study = Study::Monochrome;
    save_draft(&paths, &other).unwrap();
    cx.simulate_keystrokes("ctrl-b home enter");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Edit a copy").is_none());
    let row = tree.find(Role::Button, "Open draft Gust").unwrap();
    let result = crowbar_theme::hex(other.colors().accent);
    assert_ne!(other.accent.rgb(), other.colors().accent);
    assert_eq!(row.value, Some(format!("Monochrome · Dark · {result}")));
    assert!(tree.find(Role::Button, "Save as new theme…").is_some());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().revision(), 2);
        assert_eq!(s.library.drafts[0].info.revision, 2);
    });
    cx.simulate_keystrokes("ctrl-3 ctrl-s");
    cx.run_until_parked();
    let saved = open_draft(&paths, "sail").unwrap();
    assert_eq!(saved.revision(), 3);
    assert_eq!(saved.name, "Gust");
    assert_eq!(saved.study, Study::Vivid);
}

#[gpui::test]
fn a_missing_draft_can_be_saved_as_a_copy_with_its_open_picture(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{AppearancePaths, drafts::open_draft};
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Sun.png");
    image::RgbImage::from_pixel(16, 9, image::Rgb([235, 165, 26]))
        .save(&picture)
        .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), Some(picture.clone()));
    cx.simulate_keystrokes("b a y ctrl-s");
    cx.run_until_parked();
    let preview = open_draft(&paths, "bay").unwrap().pictures()[0].preview().clone();
    std::fs::remove_file(picture).unwrap();
    std::fs::remove_dir_all(dir.path().join("config/theme-drafts/bay")).unwrap();
    cx.simulate_keystrokes("ctrl-l ctrl-s");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Edit a copy").is_some());
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty() && s.error);
        assert!(
            s.controls
                .get(&super::StudioControl::DraftAction)
                .unwrap()
                .is_focused(w)
        );
    });
    cx.simulate_keystrokes("enter g u l f ctrl-s");
    cx.run_until_parked();
    let copy = open_draft(&paths, "gulf").unwrap();
    assert_eq!(copy.revision(), 1);
    assert_eq!(copy.variant, super::Appearance::Light);
    assert_eq!(copy.pictures()[0].preview(), &preview);
    assert!(open_draft(&paths, "bay").is_err());
    assert!(store.saved_appearance().unwrap().is_none());
}

fn replace_open_draft(cx: &mut TestAppContext, edit: &str, revision: u64) {
    use crowbar_actions::appearance::{
        AppearancePaths,
        drafts::{Draft, PictureUse, open_draft, save_draft},
    };
    use crowbar_ui::assert_window_tree;
    use gpui::Role;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let picture = dir.path().join("Sky.png");
    let create = |color| {
        image::RgbImage::from_pixel(16, 9, image::Rgb(color))
            .save(&picture)
            .unwrap();
        let mut draft = Draft::blank();
        draft.name = "Sail".into();
        draft.picture(&picture, PictureUse::Add).unwrap();
        save_draft(&paths, &draft).unwrap()
    };
    let mut first = create([20, 176, 200]);
    for _ in 1..revision {
        first = save_draft(&paths, &first).unwrap();
    }
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-b home enter");
    cx.run_until_parked();
    std::fs::remove_dir_all(dir.path().join("config/theme-drafts/sail")).unwrap();
    let second = create([230, 156, 44]);
    std::fs::remove_file(picture).unwrap();
    cx.simulate_keystrokes(edit);
    cx.run_until_parked();
    assert!(store.get_theme("sail").is_none());
    let current = open_draft(&paths, "sail").unwrap();
    assert_eq!(current.revision(), 1);
    assert_eq!(current.pictures()[0].preview(), second.pictures()[0].preview());
    assert!(assert_window_tree(cx).find(Role::Button, "Edit a copy").is_some());
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(!s.naming_theme && s.error);
        assert!(
            s.controls
                .get(&super::StudioControl::DraftAction)
                .unwrap()
                .is_focused(w)
        );
    });
    cx.simulate_keystrokes("enter g u s t ctrl-s");
    cx.run_until_parked();
    let copy = open_draft(&paths, "gust").unwrap();
    assert_eq!(copy.pictures()[0].preview(), first.pictures()[0].preview());
    assert_eq!(copy.revision(), 1);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn saving_cannot_replace_a_recreated_draft_with_the_same_revision(cx: &mut TestAppContext) {
    replace_open_draft(cx, "ctrl-3 ctrl-s", 1);
}

#[gpui::test]
fn saving_a_theme_cannot_publish_the_picture_of_a_recreated_draft(cx: &mut TestAppContext) {
    replace_open_draft(cx, "ctrl-shift-s enter", 1);
}

#[gpui::test]
fn refreshing_offers_a_copy_when_a_recreated_draft_has_a_lower_revision(cx: &mut TestAppContext) {
    replace_open_draft(cx, "ctrl-r", 2);
}

#[gpui::test]
fn saving_an_unreadable_draft_keeps_the_reason_beside_edit_a_copy(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::Role;
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_keystrokes("ctrl-n r e e f ctrl-s");
    cx.run_until_parked();
    let file = dir.path().join("config/theme-drafts/reef/draft.json");
    let original = fs::read(&file).unwrap();
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(large_text());
            s.palette.interface.weight = crowbar_theme::typography::Weight::Bold;
            cx.notify();
        });
    });
    cx.simulate_keystrokes("f11");
    cx.simulate_resize(gpui::size(gpui::px(213.), gpui::px(133.)));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let reason = if fs::File::open(&file).is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied) {
        "No permission to read this draft."
    } else {
        fs::write(&file, b"{}").unwrap();
        "This draft is damaged or uses an unsupported format."
    };
    cx.simulate_keystrokes("ctrl-l ctrl-s");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    let status = tree.find(Role::Status, reason).unwrap().bounds.unwrap();
    let text = cx.debug_bounds("Draft message").unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        f64::from(f32::from(text.bottom())) * scale <= status.y1 + 1.,
        "{text:?} in {status:?}"
    );
    assert!(tree.find(Role::Button, "Edit a copy").is_some());
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty() && s.error);
        assert!(
            s.controls
                .get(&super::StudioControl::DraftAction)
                .unwrap()
                .is_focused(w)
        );
    });
    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Status, reason).is_some());
    fs::remove_file(&file).unwrap();
    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Draft not found.").is_some());
    assert!(tree.find(Role::Button, "Edit a copy").is_some());
    fs::write(&file, original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    cx.simulate_keystrokes("ctrl-r");
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Save draft").is_some());
    cx.update(|w, cx| {
        assert!(
            studio
                .read(cx)
                .controls
                .get(&super::StudioControl::DraftAction)
                .unwrap()
                .is_focused(w)
        );
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.draft.is_dirty() && !s.error);
        assert_eq!(s.design.as_ref().unwrap().revision(), 2);
    });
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
            let save = bounds(Role::Button, "Save draft");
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
