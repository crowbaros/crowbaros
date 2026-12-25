// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, says, tree, typed};
use crate::ui::{Action, preview::Scene};
use crowbar_actions::appearance::library::open_theme;
use crowbar_theme::{
    Appearance, ThemeColors,
    accessibility::display_colors,
    builtin,
    editing::{Link, Role as Ink, Vision, measurements},
    extract::Study,
};
use gpui::{Entity, Modifiers, MouseButton, Role, TestAppContext, Toggled, VisualTestContext, point, px};

fn colors(studio: &Entity<crate::ui::Studio>, cx: &mut VisualTestContext) -> ThemeColors {
    read(studio, cx, |s| s.theme().unwrap().colors())
}

#[gpui::test]
fn a_color_opens_in_its_place_and_typing_shows_at_once_as_one_step(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Canvas");
    let shown = tree(cx);
    assert_eq!(shown.assert_visible(Role::Button, "Canvas").expanded, Some(true));
    shown.assert_visible(Role::Group, "Edit Canvas");
    keys(cx, "ctrl-a");
    typed(cx, "402030");
    assert_eq!(colors(&studio, cx).canvas, 0x402030);
    for (tab, text) in [("RGB", "64 32 48"), ("HSL", "330 33.333% 18.824%"), ("HEX", "#402030")] {
        click(cx, Role::RadioButton, tab);
        let field = tree(cx).assert_visible(Role::TextInput, "Color value").clone();
        assert_eq!(field.value.as_deref(), Some(text));
    }
    keys(cx, "ctrl-z");
    assert_eq!(colors(&studio, cx), before);
    read(&studio, cx, |s| assert!(!s.dirty()));
    keys(cx, "ctrl-shift-z");
    assert_eq!(colors(&studio, cx).canvas, 0x402030);
    keys(cx, "escape");
    let shown = tree(cx);
    assert!(shown.find(Role::Group, "Edit Canvas").is_none());
    assert!(shown.assert_visible(Role::Button, "Canvas").focused);
}

#[gpui::test]
fn a_value_that_is_not_a_color_explains_the_format_and_changes_nothing(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Text");
    keys(cx, "ctrl-a");
    typed(cx, "teal");
    says(cx, "Use six hex digits");
    assert_eq!(colors(&studio, cx), before);
    click(cx, Role::Button, "Muted");
    let field = tree(cx).assert_visible(Role::TextInput, "Color value").clone();
    assert_eq!(field.value, Some(crowbar_theme::hex(before.muted)));
    click(cx, Role::RadioButton, "OKLCH");
    keys(cx, "tab");
    press(&studio, cx, Key::ClosePicker);
    click(cx, Role::Button, "Muted");
    keys(cx, "ctrl-a");
    typed(cx, "80% 0.4 30");
    says(cx, "Made less vivid");
    assert_ne!(colors(&studio, cx).muted, before.muted);
}

fn center(cx: &mut VisualTestContext, name: &str) -> gpui::Point<gpui::Pixels> {
    let shown = tree(cx);
    let scale = cx.update(|w, _| w.scale_factor());
    shown.assert_visible(Role::Slider, name).center_logical(scale).unwrap()
}

#[gpui::test]
fn dragging_the_plane_repaints_the_preview_and_leaves_one_step(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Elevated");
    let from = center(cx, "Lightness and chroma");
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let mut seen = Vec::new();
    for step in 1..6 {
        let to = from + point(px(2. * step as f32), px(-(step as f32)));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        let theme = colors(&studio, cx);
        let shown = display_colors(Appearance::Dark, &theme).colors.surface_elevated;
        let now = theme.surface_elevated;
        cx.update(|w, _| {
            let fill = gpui::rgb(shown).into();
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|quad| quad.background.as_solid() == Some(fill) && quad.bounds.size.width.0 > 100.),
                "the preview does not show {shown:06x}"
            );
        });
        seen.push(now);
    }
    seen.dedup();
    assert!(seen.len() > 3, "{seen:x?}");
    let to = from + point(px(10.), px(-5.));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert_eq!(colors(&studio, cx).surface_elevated, *seen.last().unwrap());
    keys(cx, "ctrl-z");
    assert_eq!(colors(&studio, cx), before);
    let from = center(cx, "Hue");
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(from + point(px(40.), px(0.)), MouseButton::Left, Modifiers::none());
    assert_ne!(colors(&studio, cx), before);
    keys(cx, "escape");
    assert_eq!(colors(&studio, cx), before);
    read(&studio, cx, |s| {
        assert!(s.picker.open.is_some() && !s.dirty());
    });
    click(cx, Role::Button, "Redo");
    assert_eq!(colors(&studio, cx).surface_elevated, *seen.last().unwrap());
}

#[gpui::test]
fn a_held_key_is_one_step_and_separate_presses_are_not(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Accent");
    cx.update(|w, cx| studio.update(cx, |s, cx| s.picker.wheel.focus(w, cx)));
    keys(cx, "up");
    let first = colors(&studio, cx);
    assert_ne!(first, before);
    for _ in 0..4 {
        let event = gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("up").unwrap(),
            is_held: true,
            prefer_character_input: false,
        };
        cx.simulate_event(event);
    }
    assert_ne!(colors(&studio, cx), first);
    keys(cx, "down");
    keys(cx, "ctrl-z ctrl-z");
    assert_eq!(colors(&studio, cx), before);
}

#[gpui::test]
fn a_color_set_by_hand_can_follow_its_source_again(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    click(cx, Role::Button, "Hover");
    assert!(tree(cx).find(Role::Button, "Follow Accent").is_none());
    keys(cx, "ctrl-a");
    typed(cx, "aa3366");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().link(Ink::Hover), Link::Custom);
    });
    assert_eq!(colors(&studio, cx).inks().hover, 0xaa3366);
    click(cx, Role::Button, "Follow Accent");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().link(Ink::Hover), Link::Linked);
    });
    assert_ne!(colors(&studio, cx).inks().hover, 0xaa3366);
    click(cx, Role::Button, "Canvas");
    let shown = tree(cx);
    assert!(!shown.controls.iter().any(|item| item.name.starts_with("Follow ")));
}

#[gpui::test]
fn moods_and_accents_shape_the_palette_and_a_finished_theme_starts_without_one(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    let shown = tree(cx);
    for study in Study::ALL {
        assert_eq!(
            shown.assert_visible(Role::RadioButton, study.label()).toggled,
            Some(Toggled::False)
        );
    }
    let nord = builtin::nord().colors;
    click(cx, Role::RadioButton, "Natural");
    let natural = colors(&studio, cx);
    assert_ne!(natural, nord);
    assert_eq!(
        natural.canvas,
        Study::Natural.palette(nord.accent, Appearance::Dark).canvas
    );
    keys(cx, "ctrl-z");
    assert_eq!(colors(&studio, cx), nord);
    let offered = read(&studio, cx, |s| s.theme().unwrap().accents());
    press(&studio, cx, Key::Accent(3));
    let (sample, given) = offered[3];
    let accented = colors(&studio, cx);
    assert_eq!(accented, Study::Natural.palette(sample.rgb(), Appearance::Dark));
    assert_eq!(accented.accent, given.rgb());
    click(cx, Role::RadioButton, "Light");
    assert_eq!(
        colors(&studio, cx),
        Study::Natural.palette(sample.rgb(), Appearance::Light)
    );
    keys(cx, "ctrl-l");
    assert_eq!(colors(&studio, cx), accented);
    keys(cx, "ctrl-z ctrl-z ctrl-z");
    assert_eq!(colors(&studio, cx), nord);
    click(cx, Role::Button, "Custom accent");
    tree(cx).assert_visible(Role::Group, "Edit Starting accent");
    keys(cx, "ctrl-a");
    typed(cx, "cc5500");
    assert_eq!(colors(&studio, cx), Study::Natural.palette(0xcc5500, Appearance::Dark));
    keys(cx, "ctrl-z");
    press(&studio, cx, Key::Color(Ink::Accent));
    keys(cx, "ctrl-a");
    typed(cx, "cc5500");
    assert_eq!(colors(&studio, cx).accent, 0xcc5500);
    assert_eq!(colors(&studio, cx).canvas, nord.canvas);
}

#[gpui::test]
fn a_new_palette_drops_hand_edits_and_repairs_reads_well_and_undo_brings_them_back(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let sea = desk.picture("sea.png", [20, 176, 200]);
    let dark = builtin::nullkeel_dark();
    desk.store
        .save_custom_theme("Bay", dark.colors, Appearance::Dark, &[sea])
        .unwrap();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    for (canvas, repairs) in [("111820", false), ("ff00aa", false), ("7fb0d0", true)] {
        for saves in [false, true] {
            click(cx, Role::Button, "Canvas");
            keys(cx, "ctrl-a");
            typed(cx, canvas);
            keys(cx, "escape");
            if repairs {
                click(cx, Role::Button, "Repair");
            }
            if saves {
                keys(cx, "ctrl-s");
            }
            let edited = colors(&studio, cx);
            let acts = ["ctrl-l", "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"]
                .map(|chord| (Some(chord), chord))
                .into_iter()
                .chain([(None, "Use its colors")]);
            for (chord, name) in acts {
                match chord {
                    Some(chord) => keys(cx, chord),
                    None => press(&studio, cx, Key::PictureColors),
                }
                let fresh = colors(&studio, cx);
                assert!(
                    measurements(&fresh).iter().all(|pair| pair.contrast.passes()),
                    "{canvas} {name}"
                );
                assert_ne!(fresh.canvas, edited.canvas, "{canvas} {name}");
                assert!(tree(cx).find(Role::Button, "Repair").is_none());
                keys(cx, "ctrl-z");
                assert_eq!(colors(&studio, cx), edited, "{canvas} {name}");
            }
        }
    }
}

#[gpui::test]
fn wallpapers_are_added_chosen_sampled_and_removed_with_undo(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let sea = desk.picture("Sea glass.png", [20, 176, 200]);
    let dune = desk.picture("Warm dune.png", [192, 120, 60]);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Foam");
    let before = colors(&studio, cx);

    click(cx, Role::Button, "Add a wallpaper");
    click(cx, Role::MenuItem, "Choose image…");
    pick(cx, None);
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&sea));
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&dune));
    says(cx, "Wallpaper added.");
    assert_eq!(colors(&studio, cx), before);
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&dune));
    says(cx, "already in the theme");
    let shown = tree(cx);
    assert_eq!(
        shown.assert_visible(Role::RadioButton, "Warm Dune").toggled,
        Some(Toggled::True)
    );
    press(&studio, cx, Key::Picture(1));
    keys(cx, "left");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().selected(), Some(0)));
    click(cx, Role::Button, "Use its colors");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().accent_sample().rgb(), 0x14b0c8);
        assert_eq!(s.theme().unwrap().pictures().len(), 2);
    });
    press(&studio, cx, Key::Picture(0));
    keys(cx, "delete");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().pictures().len(), 1);
        assert_eq!(s.session.as_ref().unwrap().tiles.len(), 1);
    });
    keys(cx, "ctrl-z");
    keys(cx, "ctrl-s");
    let saved = desk.store.get_theme("foam").unwrap();
    assert_eq!(saved.backgrounds, ["sea-glass.png", "warm-dune.png"]);
    press(&studio, cx, Key::Picture(0));
    for key in ["delete", "ctrl-s", "ctrl-z", "ctrl-s"] {
        keys(cx, key);
    }
    assert_eq!(desk.store.get_theme("foam").unwrap().backgrounds.len(), 2);
    assert_eq!(open_theme(&desk.paths, "foam").unwrap().pictures().len(), 2);
    desk.untouched();
}

#[gpui::test]
fn dropped_pictures_join_the_open_theme_and_a_refused_one_changes_nothing(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let files =
        [("one.png", [20, 90, 160]), ("two.png", [230, 150, 48])].map(|(name, color)| desk.picture(name, color));
    let bad = desk.dir.path().join("bad.png");
    std::fs::write(&bad, "text").unwrap();
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    let mut drop = |paths: Vec<std::path::PathBuf>| {
        let position = point(px(454.), px(315.));
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position,
            paths: gpui::ExternalPaths(paths.into_iter().collect()),
        });
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        cx.run_until_parked();
        read(&studio, cx, |s| (s.theme().unwrap().pictures().len(), s.error))
    };
    let [one, two] = files;
    assert_eq!(drop(vec![one.clone(), bad.clone(), two.clone()]), (0, true));
    assert_eq!(drop(vec![one, two]), (2, false));
    assert_eq!(drop(vec![bad]), (2, true));
    says(cx, "“bad.png” was not added.");
    desk.untouched();
}

#[gpui::test]
fn a_wallpaper_of_another_theme_can_be_found_and_added(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    let sea = desk.picture("sea.png", [20, 176, 200]);
    let dune = desk.picture("dune.png", [192, 120, 60]);
    desk.save("Coast", &[sea]);
    desk.save("Desert", &[dune]);
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    click(cx, Role::Button, "Add a wallpaper");
    click(cx, Role::MenuItem, "From your wallpapers…");
    let listed = |cx: &mut VisualTestContext, name: &str| tree(cx).find(Role::Button, name).is_some();
    assert!(listed(cx, "Add Dune") && listed(cx, "Add Sea"));
    typed(cx, "coast");
    assert!(!listed(cx, "Add Dune"));
    keys(cx, "down enter");

    assert!(
        tree(cx)
            .assert_visible(Role::Button, "Add Sea")
            .value
            .as_ref()
            .unwrap()
            .contains("Added")
    );
    keys(cx, "escape");
    read(&studio, cx, |s| {
        assert!(s.page.is_none() && s.dirty());
        assert_eq!(s.theme().unwrap().pictures()[0].name(), "sea.png");
    });
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("bay").unwrap().backgrounds, ["sea.png"]);
    assert_eq!(desk.store.get_theme("coast").unwrap().backgrounds, ["sea.png"]);
}

#[gpui::test]
fn a_wallpaper_the_theme_refuses_is_not_marked_as_added(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    let many: Vec<_> = (0..15u8)
        .map(|n| desk.picture(&format!("p{n}.png"), [n * 9, 30, 90]))
        .collect();
    desk.save("Full", &many);
    let two = [("a.png", [200, 1, 1]), ("b.png", [1, 200, 1])].map(|(name, color)| desk.picture(name, color));
    desk.save("Bay", &two);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "full");
    keys(cx, "ctrl-shift-w");
    typed(cx, "Bay");
    click(cx, Role::Button, "Add A");
    click(cx, Role::Button, "Add B");
    says(cx, "at most 16 wallpapers");
    let added = |cx: &mut VisualTestContext, name: &str| {
        let shown = tree(cx);
        shown
            .assert_visible(Role::Button, name)
            .value
            .as_ref()
            .unwrap()
            .contains("Added")
    };
    assert!(added(cx, "Add A") && !added(cx, "Add B"));
    keys(cx, "escape");
    click(cx, Role::Button, "Remove");
    keys(cx, "ctrl-shift-w");
    typed(cx, "Bay");
    click(cx, Role::Button, "Add B");
    assert!(added(cx, "Add B"));
}

#[gpui::test]
fn the_eyedropper_takes_a_color_from_the_wallpaper_by_pointer_and_keyboard(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let path = desk.dir.path().join("split.png");
    image::RgbImage::from_fn(20, 10, |x, _| {
        image::Rgb(if x < 10 { [200, 30, 40] } else { [30, 60, 200] })
    })
    .save(&path)
    .unwrap();
    desk.save("Bay", &[path]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Accent");
    click(cx, Role::Button, "Pick from the wallpaper");
    tree(cx).assert_visible(Role::Button, "Sample the wallpaper");
    keys(cx, "escape");
    assert_eq!(colors(&studio, cx), before);
    tree(cx).assert_visible(Role::Group, "Edit Accent");
    click(cx, Role::Button, "Pick from the wallpaper");
    keys(cx, "home enter");
    assert_eq!(colors(&studio, cx).accent, 0xc81e28);
    click(cx, Role::Button, "Pick from the wallpaper");
    let shown = tree(cx);
    let bounds = shown
        .assert_visible(Role::Button, "Sample the wallpaper")
        .bounds
        .unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let at = point(
        px(((bounds.x1 - 8.) / scale) as f32),
        px(((bounds.y0 + 8.) / scale) as f32),
    );
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(colors(&studio, cx).accent, 0x1e3cc8);
    keys(cx, "ctrl-z ctrl-z");
    assert_eq!(colors(&studio, cx), before);
}

#[gpui::test]
fn the_eyedropper_follows_the_picture_that_undo_redo_and_revert_bring_back(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let sea = desk.picture("sea.png", [20, 176, 200]);
    let wide = desk.dir.path().join("wide.png");
    image::RgbImage::from_pixel(64, 8, image::Rgb([200, 30, 40]))
        .save(&wide)
        .unwrap();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    for file in [&sea, &wide] {
        keys(cx, "ctrl-shift-o");
        pick(cx, Some(file));
    }
    press(&studio, cx, Key::Color(Ink::Text));
    press(&studio, cx, Key::Sample);
    let sampled = |cx: &mut VisualTestContext| {
        keys(cx, "end");
        let shown = tree(cx);
        let of = |name| shown.find(Role::Button, name).and_then(|item| item.value.clone());
        of("Sample the wallpaper").or_else(|| of("Sample the palette")).unwrap()
    };
    assert_eq!(sampled(cx), "#c81e28 · 64, 8");
    keys(cx, "ctrl-z");
    assert_eq!(sampled(cx), "#14b0c8 · 32, 18");
    keys(cx, "ctrl-z");
    assert!(sampled(cx).contains("Bright white"));
    keys(cx, "ctrl-shift-z ctrl-shift-z");
    assert_eq!(sampled(cx), "#c81e28 · 64, 8");
    keys(cx, "enter");
    assert_eq!(colors(&studio, cx).text, 0xc81e28);
}

#[gpui::test]
fn a_failing_pair_is_named_and_one_click_repairs_it(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let mut hard = builtin::nullkeel_dark().colors;
    hard.muted = 0x3a4650;
    desk.store
        .save_custom_theme("Fog", hard.clone(), Appearance::Dark, &[])
        .unwrap();
    let (studio, cx) = desk.open(cx);
    assert!(tree(cx).find(Role::Button, "Repair").is_none());
    choose(&studio, cx, "fog");
    says(cx, "Muted text is hard to read in a selected row");
    click(cx, Role::Button, "Repair");
    let repaired = colors(&studio, cx);
    assert!(measurements(&repaired).iter().all(|pair| pair.contrast.passes()));
    assert_eq!(repaired.canvas, hard.canvas);
    let shown = tree(cx);
    assert!(shown.find(Role::Button, "Repair").is_none());
    says(cx, "Contrast repaired.");
    keys(cx, "ctrl-z");
    assert_eq!(colors(&studio, cx), hard);
}

fn fills(cx: &mut VisualTestContext, color: u32) -> bool {
    cx.run_until_parked();
    cx.update(|w, _| {
        let fill = gpui::rgb(color).into();
        w.painted_quads()
            .iter()
            .any(|quad| quad.background.as_solid() == Some(fill) && quad.bounds.size.width.0 > 100.)
    })
}

#[gpui::test]
fn a_canvas_no_ink_can_be_read_on_shows_in_the_preview_and_a_repair_keeps_its_hue(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "gruvbox-dark");
    click(cx, Role::Button, "Canvas");
    keys(cx, "ctrl-a");
    typed(cx, "7fb0d0");
    assert!(fills(cx, 0x7fb0d0));
    says(cx, "The desktop would use Nullkeel Dark instead");
    click(cx, Role::Button, "Repair");
    let gruvbox = builtin::gruvbox_dark().colors;
    let repaired = colors(&studio, cx);
    assert!(measurements(&repaired).iter().all(|pair| pair.contrast.passes()));
    assert_eq!(repaired.surface, gruvbox.surface);
    let [_, chroma, hue] = crowbar_theme::editing::rgb_to_oklch(repaired.canvas);
    let [_, _, blue] = crowbar_theme::editing::rgb_to_oklch(0x7fb0d0);
    assert!(chroma > 0.02 && (hue - blue).abs() < 5., "{:06x}", repaired.canvas);
    assert!(fills(cx, repaired.canvas));
}

#[gpui::test]
fn the_preview_keeps_its_size_while_colors_open_fail_and_pass(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    for (width, height) in [(1440., 900.), (760., 560.), (640., 420.)] {
        super::resize(cx, width, height);
        let frame = |cx: &mut VisualTestContext| tree(cx).assert_visible(Role::Group, "Live preview").bounds;
        let before = frame(cx);
        press(&studio, cx, Key::Color(Ink::Muted));
        assert_eq!(frame(cx), before, "{width}");
        keys(cx, "ctrl-a");
        typed(cx, "202830");
        tree(cx).assert_visible(Role::Button, "Repair");
        assert_eq!(frame(cx), before, "{width}");
        keys(cx, "ctrl-z escape");
        assert_eq!(frame(cx), before, "{width}");
    }
}

#[gpui::test]
fn the_preview_shows_each_scene_in_the_themes_own_colors(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nullkeel-light");
    let theme = builtin::nullkeel_light().colors;
    for (tab, fill) in [
        ("Code and terminal", theme.surface),
        ("Controls and Agent", theme.accent),
        ("Desktop", theme.surface_elevated),
    ] {
        click(cx, Role::Tab, tab);
        let shown = tree(cx);
        assert_eq!(shown.assert_visible(Role::Tab, tab).selected, Some(true));
        cx.update(|w, _| {
            let fill = gpui::rgb(fill).into();
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|quad| quad.background.as_solid() == Some(fill)),
                "{tab}"
            );
        });
    }
}

#[gpui::test]
fn color_vision_changes_the_preview_alone(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let before = colors(&studio, cx);
    click(cx, Role::Button, "Color vision");
    click(cx, Role::MenuItem, "Deuteranopia");
    read(&studio, cx, |s| {
        assert_eq!(s.preview.vision, Vision::Deuteranopia);
        assert!(!s.dirty());
    });
    assert_eq!(colors(&studio, cx), before);
    let seen = Vision::Deuteranopia.show(before.accent);
    cx.update(|w, _| {
        let fill = gpui::rgb(seen).into();
        assert!(
            w.painted_quads()
                .iter()
                .any(|quad| quad.background.as_solid() == Some(fill))
        );
    });
    tree(cx).assert_visible(Role::Button, "Deuteranopia");
}

#[gpui::test]
fn the_switch_goes_off_at_once_when_no_launcher_can_show_a_preview(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-3");
    read(&studio, cx, |s| assert!(s.live_edit().is_none()));
    click(cx, Role::Switch, "Preview on desktop");
    says(cx, "The desktop cannot show a preview now.");
    assert_eq!(switch(cx), Some(Toggled::False));
    read(&studio, cx, |s| assert!(s.live_edit().is_none()));
}

fn switch(cx: &mut VisualTestContext) -> Option<Toggled> {
    tree(cx).assert_visible(Role::Switch, "Preview on desktop").toggled
}

fn launcher(desk: &mut Desk) -> std::os::unix::net::UnixListener {
    let socket = desk.dir.path().join("launcher");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    desk.paths = desk.paths.clone().with_launcher_socket(socket);
    listener
}

#[gpui::test]
async fn a_theme_changed_elsewhere_stays_on_the_desktop_while_the_switch_is_on(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{library::save_theme, preview_fixture};
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let listener = launcher(&mut desk);
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    keys(cx, "ctrl-3");
    let first = preview_fixture::receive(&listener);
    click(cx, Role::Switch, "Preview on desktop");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = first.join().unwrap();
    let mut other = open_theme(&desk.paths, "bay").unwrap();
    other.name = "Cove".into();
    save_theme(&desk.paths, &other).unwrap();
    keys(cx, "ctrl-r");
    read(&studio, cx, |s| {
        assert!(s.superseded() && s.desktop.showing());
    });
    assert_eq!(switch(cx), Some(Toggled::True));
    click(cx, Role::Switch, "Preview on desktop");
    shown.assert_released();
}

#[gpui::test]
async fn an_answer_that_arrives_while_another_theme_opens_leaves_the_switch_on(cx: &mut TestAppContext) {
    use crate::ui::library::RowId;
    use crowbar_actions::appearance::preview_fixture;
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let listener = launcher(&mut desk);
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    let first = preview_fixture::receive(&listener);
    click(cx, Role::Switch, "Preview on desktop");
    let shown = first.join().unwrap();
    while !read(&studio, cx, |s| s.desktop.showing()) {
        std::thread::yield_now();
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    let second = preview_fixture::receive(&listener);
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(Action::Choose(RowId::Theme("bay".into())), w, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(switch(cx), Some(Toggled::True));
    second.join().unwrap();
    drop(shown);
}

#[gpui::test]
fn revert_goes_back_to_what_is_saved_and_can_be_undone(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    assert!(tree(cx).find(Role::Button, "Revert").is_none());
    keys(cx, "ctrl-3 ctrl-l");
    let edited = colors(&studio, cx);
    click(cx, Role::Button, "Revert");
    assert_eq!(colors(&studio, cx), builtin::nord().colors);
    read(&studio, cx, |s| assert!(!s.dirty()));
    click(cx, Role::Button, "Undo");
    assert_eq!(colors(&studio, cx), edited);
    let count = std::iter::from_fn(|| {
        cx.update(|w, cx| {
            studio.update(cx, |s, cx| {
                let more = s.session.as_ref().unwrap().can_step(true);
                s.execute(Action::Undo, w, cx);
                more.then_some(())
            })
        })
    })
    .count();
    assert_eq!(count, 2);
    assert_eq!(colors(&studio, cx), builtin::nord().colors);
}

#[gpui::test]
fn the_arrows_walk_the_colors_and_a_terminal_color_shows_the_terminal(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-e");
    assert!(tree(cx).assert_visible(Role::Button, "Canvas").focused);
    keys(cx, "right down");
    assert!(tree(cx).assert_visible(Role::Button, "Line").focused);
    keys(cx, "end home");
    assert!(tree(cx).assert_visible(Role::Button, "Canvas").focused);
    read(&studio, cx, |s| assert_eq!(s.preview.scene, Scene::Desktop));
    press(&studio, cx, Key::Color(Ink::Ansi12));
    read(&studio, cx, |s| {
        assert_eq!(s.preview.scene, Scene::Code);
        assert_eq!(s.picker.open, Some(Some(Ink::Ansi12)));
    });
}

#[gpui::test]
async fn the_desktop_follows_each_edit_and_is_released_when_the_switch_goes_off(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let listener = launcher(&mut desk);
    let (studio, cx) = desk.open(cx);
    click(cx, Role::Button, "Accent");
    let first = preview_fixture::receive(&listener);
    click(cx, Role::Switch, "Preview on desktop");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = first.join().unwrap();
    assert_eq!(shown.edit.active.colors.accent, builtin::nullkeel_dark().colors.accent);
    let second = preview_fixture::receive(&listener);
    cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Color(Some(Ink::Canvas)), w, cx)));
    keys(cx, "ctrl-a");
    cx.simulate_input("101820");
    cx.run_until_parked();
    let edited = second.join().unwrap();
    assert_eq!(edited.edit.active.theme_id, "theme-preview");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    click(cx, Role::Switch, "Preview on desktop");
    read(&studio, cx, |s| assert!(!s.desktop.showing()));
    edited.assert_released();
    desk.untouched();
}

#[gpui::test]
async fn a_preview_the_desktop_ends_turns_the_switch_off_and_says_so(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let listener = launcher(&mut desk);
    let (studio, cx) = desk.open(cx);
    let first = preview_fixture::receive(&listener);
    click(cx, Role::Switch, "Preview on desktop");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    drop(first.join().unwrap());
    cx.condition(&studio, |s, _| !s.preview.on_desktop).await;
    drop(listener);
    click(cx, Role::Switch, "Preview on desktop");
    cx.condition(&studio, |s, _| !s.preview.on_desktop).await;
    says(cx, "The desktop cannot show a preview now.");
    desk.untouched();
}

#[gpui::test]
async fn the_keyboard_switches_a_preview_on_again_after_the_desktop_ended_it(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let listener = launcher(&mut desk);
    let (studio, cx) = desk.open(cx);
    cx.update(|w, cx| studio.update(cx, |s, cx| s.focus_on(Key::Desktop, w, cx)));
    for _ in 0..2 {
        let next = preview_fixture::receive(&listener);
        keys(cx, "enter");
        cx.condition(&studio, |s, _| s.desktop.showing()).await;
        drop(next.join().unwrap());
        while read(&studio, cx, |s| s.preview.on_desktop) {
            std::thread::yield_now();
            cx.run_until_parked();
        }
        read(&studio, cx, |s| {
            assert!(!s.desktop.asked());
            assert_eq!(s.message, "The desktop preview ended.");
        });
    }
}
