// SPDX-License-Identifier: MIT

use super::add_harbor;
use super::compact::{focused, focused_control, resize, visible, wheel};
use super::tests::{
    apply, apply_theme, click_control, fake_backends, focused_radio, keypress, notify, palette, search_theme,
};
use crate::{Settings, pages::PageId};
use crowbar_actions::{
    ActionError,
    appearance::{self, AppearanceChange, AppearancePaths, WallpaperChange},
};
use crowbar_theme::{
    Theme, contrast_ratio,
    preferences::Wallpaper,
    typography::TextSize,
    wallpaper::{Plain, SetupEdits},
};
use crowbar_ui::{TreeReport, assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, Toggled, VisualTestContext, px};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub(super) const UNDO: &str = "Undo the last change";

pub(super) fn open(
    cx: &mut TestAppContext,
    paths: &AppearancePaths,
    backends: crate::pages::Backends,
) -> (Entity<Settings>, &'static mut VisualTestContext) {
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let paths = paths.clone();
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    let cx = Box::leak(Box::new(cx.clone()));
    (view, cx)
}

pub(super) fn theme_on_desktop(paths: &AppearancePaths) -> String {
    appearance::get(paths).unwrap().theme_id
}

pub(super) fn chosen(tree: &TreeReport, name: &str) -> bool {
    tree.find(Role::RadioButton, name).unwrap().toggled == Some(Toggled::True)
}

fn cards(tree: &TreeReport) -> usize {
    let card = |item: &&crowbar_ui::TreeControl| item.role == Role::RadioButton && item.name.starts_with("Theme: ");
    tree.controls.iter().filter(card).count()
}

pub(super) fn personal(paths: &AppearancePaths, name: &str, pictures: &[PathBuf]) -> Theme {
    let nord = crowbar_theme::builtin::nord();
    paths
        .theme_store()
        .save_custom_theme(name, nord.colors, nord.appearance, pictures)
        .unwrap()
}

pub(super) fn pictures(dir: &tempfile::TempDir, count: u8) -> Vec<PathBuf> {
    (1..=count)
        .map(|i| {
            let file = dir.path().join(format!("evening-{i:02}.png"));
            image::RgbaImage::from_pixel(3, 2, image::Rgba([i, 40, 75, 255]))
                .save(&file)
                .unwrap();
            file
        })
        .collect()
}

#[gpui::test]
fn a_clicked_theme_is_marked_and_applied_without_a_second_step(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    let before = palette(cx, &view);
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    let tree = assert_window_tree(cx);
    assert!(chosen(&tree, "Theme: Nullkeel Light") && !chosen(&tree, "Theme: Nullkeel Dark"));
    assert!(tree.find(Role::Status, "Active theme: Nullkeel Light").is_some());
    let saved = appearance::get(&paths).unwrap();
    assert_eq!((saved.theme_id.as_str(), saved.revision), ("nullkeel-light", 2));
    assert_ne!(palette(cx, &view).is_dark, before.is_dark);
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    assert_eq!(
        appearance::get(&paths).unwrap().revision,
        2,
        "choosing it again changes nothing"
    );
    click_control(cx, Role::RadioButton, "Wallpaper: Nightwatch");
    assert_eq!(
        appearance::get(&paths).unwrap().selected_background.as_deref(),
        Some("nightwatch.png")
    );
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Nightwatch"));
}

#[gpui::test]
fn the_window_shows_a_choice_while_it_is_still_being_written(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            let page = &mut this.pages.wallpapers.appearance;
            page.use_theme("nullkeel-light", cx);
            page.use_theme("nullkeel-black", cx);
        });
    });
    assert_eq!(palette(cx, &view).canvas, 0);
    assert_eq!(theme_on_desktop(&paths), "nullkeel-dark");
    cx.run_until_parked();
    let saved = appearance::get(&paths).unwrap();
    assert_eq!((saved.theme_id.as_str(), saved.revision), ("nullkeel-black", 3));
}

#[gpui::test]
fn closing_waits_for_the_last_choice_to_be_written(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let page = &mut this.pages.wallpapers.appearance;
            page.use_theme("nullkeel-light", cx);
            assert!(!this.request_window_close(window, cx));
        });
    });
    cx.run_until_parked();
    assert_eq!(theme_on_desktop(&paths), "nullkeel-light");
    let closes = cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(closes);
}

#[gpui::test]
fn a_refusal_brings_the_page_forward_before_the_window_closes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    let (view, cx) = open(cx, &paths, backends);
    let file = paths
        .theme_store()
        .resolve_background_path(&harbor, Some("harbor-east.png"))
        .unwrap();
    fs::write(file, b"broken").unwrap();
    let close =
        |cx: &mut VisualTestContext| cx.update(|w, cx| view.update(cx, |this, cx| this.request_window_close(w, cx)));
    for (width, height) in [(980., 720.), (360., 560.)] {
        for closing_first in [true, false] {
            resize(cx, width, height);
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.select_page(PageId::Appearance, window, cx);
                    this.pages.wallpapers.appearance.use_theme(&harbor.id, cx);
                    this.select_page(PageId::Displays, window, cx);
                });
            });
            if !closing_first {
                cx.run_until_parked();
                assert!(cx.read(|cx| view.read(cx).page == PageId::Displays));
            }
            assert!(!close(cx));
            cx.run_until_parked();
            assert!(cx.read(|cx| view.read(cx).page == PageId::Appearance));
            assert!(focused_control(cx).1.ends_with("Appearance"));
            if width < 500. {
                click_control(cx, Role::Button, "Error details");
            }
            let tree = assert_window_tree(cx);
            let refused = |item: &&crowbar_ui::TreeControl| item.name.starts_with("Harbor was not applied. ");
            assert!(tree.controls.iter().any(|item| refused(&item) && !item.hidden));
            assert!(close(cx));
        }
    }
}

#[gpui::test]
fn a_refused_theme_goes_back_and_says_why(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    let (_, cx) = open(cx, &paths, backends);
    let file = paths
        .theme_store()
        .resolve_background_path(&harbor, Some("harbor-east.png"))
        .unwrap();
    fs::write(file, b"broken").unwrap();
    search_theme(cx, "harbor");
    let tree = assert_window_tree(cx);
    assert!(!chosen(&tree, "Theme: Harbor"));
    assert!(tree.find(Role::Status, "Active theme: Nullkeel Dark").is_some());
    let refused = |item: &&crowbar_ui::TreeControl| item.name.starts_with("Harbor was not applied. ");
    assert!(tree.controls.iter().any(|item| refused(&item) && !item.hidden));
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    assert!(assert_window_tree(cx).controls.iter().any(|item| refused(&item)));
    keypress(cx, "escape");
    resize(cx, 980., 720.);
    search_theme(cx, "warm");
    let tree = assert_window_tree(cx);
    assert!(!tree.controls.iter().any(|item| refused(&item)));
    assert_eq!(theme_on_desktop(&paths), "warm-paper");
}

#[gpui::test]
fn a_locked_settings_folder_is_named_with_the_remedy(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nord", None);
    let folder = paths.theme_store().appearance_directory();
    let (_, cx) = open(cx, &paths, backends);
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    let locked = fs::write(folder.join("probe"), b"").is_err();
    search_theme(cx, "warm");
    allow(0o700);
    if locked {
        let message = format!(
            "Warm Paper was not applied. CrowbarOS cannot use {}. Give your account read and write access to that \
             folder, then try again.",
            folder.display()
        );
        visible(cx, Role::Status, &message);
    }
}

#[gpui::test]
fn the_action_stays_beside_the_sample_and_the_pictures_end_level_with_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let name = "A quietly glowing harbor under the northern lights";
    let evening = personal(&paths, name, &pictures(&dir, 16));
    apply_theme(&paths, &evening.id, Some("evening-01.png"));
    let (_, cx) = open(cx, &paths, backends);
    for width in [1260., 1440., 1920., 2400., 3440.] {
        resize(cx, width, 900.);
        let place = |cx: &mut VisualTestContext, role: Role, name: &str| {
            assert_window_tree(cx).find(role, name).unwrap().bounds.unwrap()
        };
        let sample = format!("Desktop preview: {name} · Evening 01");
        let sample = place(cx, Role::Image, &sample);
        let folded = place(cx, Role::Button, "Customize");
        let first = place(cx, Role::RadioButton, "Wallpaper: Evening 01");
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!((folded.y1 - sample.y1).abs() < 1.5, "{width}: {folded:?} {sample:?}");
        let past = first.y1 - sample.y1 - 4. * scale;
        assert!(past.abs() < 2.5, "{width}: {first:?} {sample:?}");
        let tree = assert_window_tree(cx);
        let tiles = tree.controls.iter().filter(|item| item.name.starts_with("Wallpaper: "));
        let end = tiles.filter_map(|item| item.bounds).map(|b| b.x1).fold(0., f64::max);
        let search = cx.debug_bounds("Theme search field").unwrap().right();
        let past = end - (f64::from(f32::from(search)) + 4.) * scale;
        assert!(
            past.abs() < 1.5,
            "{width}: the last picture ends {past} past the search field"
        );
        click_control(cx, Role::Button, "Show all 16 wallpapers");
        assert_eq!(place(cx, Role::Button, "Customize"), folded, "{width}");
        click_control(cx, Role::Button, "Show fewer wallpapers");
    }
}

#[gpui::test]
fn the_gallery_fills_a_wide_window_and_draws_only_what_is_near_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=140 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    let themes = paths.theme_store().list_themes().len();
    let (view, cx) = open(cx, &paths, backends);
    let mut columns = Vec::new();
    for (width, height) in [(800., 640.), (980., 720.), (1920., 1080.), (3840., 2160.)] {
        resize(cx, width, height);
        let tree = assert_window_tree(cx);
        let bounds = |name: &str| tree.find(Role::RadioButton, name).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let first = bounds("Theme: Nullkeel Dark");
        let row: Vec<_> = tree
            .controls
            .iter()
            .filter(|item| {
                item.name.starts_with("Theme: ") && item.bounds.is_some_and(|b| (b.y0 - first.y0).abs() < 1.)
            })
            .map(|item| item.bounds.unwrap())
            .collect();
        let right = row.iter().map(|b| b.x1).fold(0., f64::max);
        assert!(right >= (f64::from(width) - 25.) * scale, "{width}: {right}");
        assert!(row.iter().all(|b| b.width() <= 540. * scale), "{width}");
        columns.push(row.len());
        assert!(
            cards(&tree) < themes,
            "{width}×{height} draws {} of {themes}",
            cards(&tree)
        );
        let scroll = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.clone());
        assert!(scroll.max_offset().y > px(0.));
        assert!(tree.find(Role::ScrollBar, "Browse themes").is_none());
    }
    assert!(columns.is_sorted() && columns[0] >= 3 && columns[3] >= 8, "{columns:?}");
}

#[gpui::test]
fn the_keyboard_reaches_every_theme_and_chooses_only_on_enter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=60 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    let names: Vec<_> = paths
        .theme_store()
        .list_themes()
        .into_iter()
        .map(|theme| theme.name)
        .collect();
    let (_, cx) = open(cx, &paths, backends);
    for (width, height) in [(980., 720.), (360., 560.), (213., 133.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-f");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Nullkeel Dark");
        for name in names.iter().skip(1) {
            keypress(cx, "right");
            focused(cx, Role::RadioButton, &format!("Theme: {name}"));
        }
        keypress(cx, "right");
        focused(cx, Role::RadioButton, "Theme: Custom 060");
        keypress(cx, "pageup");
        keypress(cx, "home");
        focused(cx, Role::RadioButton, "Theme: Nullkeel Dark");
        keypress(cx, "pagedown");
        keypress(cx, "end");
        focused(cx, Role::RadioButton, "Theme: Custom 060");
        assert_eq!(theme_on_desktop(&paths), "nullkeel-dark");
    }
    keypress(cx, "enter");
    assert_eq!(theme_on_desktop(&paths), "custom-060");
    focused_radio(cx, "Theme: Custom 060");
}

#[gpui::test]
fn scrolling_the_page_brings_more_cards_and_chooses_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=60 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    let (_, cx) = open(cx, &paths, backends);
    let before = appearance::get(&paths).unwrap();
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Theme: Custom 060")
            .is_none()
    );
    wheel(cx, -400.);
    let tree = assert_window_tree(cx);
    let last = tree.find(Role::RadioButton, "Theme: Custom 060").unwrap();
    assert!(!last.hidden);
    click_control(cx, Role::RadioButton, "Theme: Custom 060");
    assert_eq!(theme_on_desktop(&paths), "custom-060");
    keypress(cx, "ctrl-z");
    assert_eq!(theme_on_desktop(&paths), before.theme_id);
    focused(cx, Role::RadioButton, "Theme: Custom 060");
    keypress(cx, "ctrl-f");
    cx.simulate_input("custom");
    cx.run_until_parked();
    assert!(cards(&assert_window_tree(cx)) > 4);
    keypress(cx, "escape");
}

#[gpui::test]
fn dark_light_and_search_narrow_the_gallery_and_an_empty_result_offers_all(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    let (_, cx) = open(cx, &paths, backends);
    let library = paths.theme_store().list_themes();
    let dark = library.iter().filter(|theme| theme.appearance.is_dark()).count();
    let count = |cx: &mut VisualTestContext, count: usize| {
        let label = if count == 1 {
            "1 theme".to_owned()
        } else {
            format!("{count} themes")
        };
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, &label).is_some(), "{label}");
        assert_eq!(cards(&tree), count.min(cards(&tree)));
    };
    count(cx, library.len());
    click_control(cx, Role::RadioButton, "Dark themes");
    count(cx, dark);
    keypress(cx, "right");
    focused_radio(cx, "Light themes");
    count(cx, library.len() - dark);
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Theme: Nullkeel Paper")
            .is_some()
    );
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Theme: Nullkeel Dark")
            .is_none()
    );

    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    cx.run_until_parked();
    visible(cx, Role::Status, "No light themes match “harbor”.");
    keypress(cx, "enter");
    assert_eq!(theme_on_desktop(&paths), "nullkeel-dark");
    click_control(cx, Role::Button, "Look in all themes");
    count(cx, 1);
    focused_radio(cx, "All themes");
    keypress(cx, "ctrl-f");
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Theme: Harbor");
    keypress(cx, "space");
    assert_eq!(theme_on_desktop(&paths), harbor.id);
    click_control(cx, Role::Button, "Clear search");
    focused_radio(cx, "Theme: Harbor");
    count(cx, library.len());
    keypress(cx, "ctrl-f");
    cx.simulate_input("zzz");
    cx.run_until_parked();
    visible(cx, Role::Status, "No themes match “zzz”.");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Look in all themes")
            .is_none()
    );
    keypress(cx, "escape");
    focused_radio(cx, "Theme: Harbor");
    for (query, name) in [
        ("mocha", "Catppuccin Mocha"),
        ("personal dark", "Harbor"),
        ("warm-paper", "Warm Paper"),
    ] {
        search_theme(cx, query);
        focused_radio(cx, &format!("Theme: {name}"));
    }
}

#[gpui::test]
fn the_search_and_its_first_match_share_the_smallest_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (396., 215.), (636., 294.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-f");
        keypress(cx, "ctrl-a");
        cx.simulate_input("warm");
        cx.run_until_parked();
        focused(cx, Role::TextInput, "Search themes");
        let card = assert_window_tree(cx)
            .find(Role::RadioButton, "Theme: Warm Paper")
            .unwrap()
            .bounds
            .unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let viewport = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.bounds());
        assert!(
            card.height() >= 20. * scale && card.y0 + 20. * scale <= f64::from(f32::from(viewport.bottom())) * scale,
            "{width}×{height}: {card:?} in {viewport:?}"
        );
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Warm Paper");
        keypress(cx, "escape");
        focused_radio(cx, "Theme: Warm Paper");
    }
}

#[gpui::test]
fn favorites_marked_elsewhere_appear_without_moving_the_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    let store = paths.theme_store();
    let (view, cx) = open(cx, &paths, backends);
    search_theme(cx, "harbor");
    for marked in [true, false] {
        store.set_favorite(&harbor.id, marked).unwrap();
        notify(cx, &view);
        focused_radio(cx, "Theme: Harbor");
        let tree = capture_window_tree(cx).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(node.description().unwrap().contains("Favorite"), marked);
    }
}

#[gpui::test]
fn a_long_strip_folds_and_keeps_the_chosen_wallpaper_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 16));
    apply_theme(&paths, &evening.id, None);
    let (_, cx) = open(cx, &paths, backends);
    let shown = |cx: &mut VisualTestContext| {
        let tree = assert_window_tree(cx);
        tree.controls
            .iter()
            .filter(|item| item.name.starts_with("Wallpaper: "))
            .count()
    };
    let first = shown(cx);
    assert!((2..6).contains(&first), "{first}");
    click_control(cx, Role::Button, "Show all 16 wallpapers");
    assert_eq!(shown(cx), 16);
    click_control(cx, Role::RadioButton, "Wallpaper: Evening 16");
    focused_radio(cx, "Wallpaper: Evening 16");
    for i in (1..16).rev() {
        keypress(cx, "left");
        focused(cx, Role::RadioButton, &format!("Wallpaper: Evening {i:02}"));
    }
    click_control(cx, Role::Button, "Show fewer wallpapers");
    assert_eq!(shown(cx), first);
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Evening 16"));
    assert_eq!(
        appearance::get(&paths).unwrap().selected_background.as_deref(),
        Some("evening-16.png")
    );
}

#[gpui::test]
fn arrows_cross_between_the_wallpapers_and_the_gallery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (_, cx) = open(cx, &paths, backends);
    for (width, height) in [(980., 720.), (213., 133.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-f");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Nullkeel Dark");
        keypress(cx, "up");
        focused_radio(cx, "Wallpaper: Signal Feather");
        keypress(cx, "right");
        let (role, name) = focused_control(cx);
        assert!(role == Role::RadioButton && name.starts_with("Wallpaper: "), "{name}");
        visible(cx, role, &name);
        keypress(cx, "down");
        focused_radio(cx, "Theme: Nullkeel Dark");
    }
    assert_eq!(appearance::get(&paths).unwrap().revision, 1);
}

#[gpui::test]
fn a_picture_set_from_another_app_leads_the_row_until_a_wallpaper_of_the_theme_is_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let (shown, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &shown, (1, 1), 1, 1, &[42; 4]).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Your picture"));
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    let kept = store.display_appearance().unwrap();
    assert!(kept.wallpaper_pinned() && kept.theme_id() == "nullkeel-light");
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Your picture"));
    click_control(cx, Role::RadioButton, "Wallpaper: Hoarfrost");
    let released = store.display_appearance().unwrap();
    assert!(!released.wallpaper_pinned());
    assert_eq!(released.identity(&store).selected_background(), Some("hoarfrost.png"));
    focused_radio(cx, "Wallpaper: Hoarfrost");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Wallpaper: Your picture")
            .is_none()
    );
    keypress(cx, "ctrl-z");
    assert!(store.display_appearance().unwrap().wallpaper_pinned());
}

#[gpui::test]
fn a_theme_without_pictures_shows_the_built_in_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let zenith = personal(&paths, "Zenith", &[]);
    apply_theme(&paths, &zenith.id, None);
    let (shown, _) = appearance::load_for_edit(&paths).unwrap();
    let label = shown.choice().builtin_wallpaper().label();
    appearance::set_personal_wallpaper(&paths, &shown, (1, 1), 1, 1, &[42; 4]).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Your picture"));
    click_control(cx, Role::RadioButton, &format!("Wallpaper: {label}"));
    assert!(!appearance::get(&paths).unwrap().wallpaper_pinned);
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Image, &format!("Desktop preview: Zenith · {label}"))
            .is_some()
    );
    focused_radio(cx, &format!("Wallpaper: {label}"));
}

#[gpui::test]
fn the_built_in_picture_of_a_theme_stays_in_the_strip_beside_whatever_is_on_the_desktop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.draw_pictures = true;
    let store = paths.theme_store();
    for (index, builtin) in Wallpaper::ALL.into_iter().enumerate() {
        let file = store.wallpaper_path(builtin);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(320, 180, image::Rgb([60 * index as u8, 80, 120]))
            .save(file)
            .unwrap();
    }
    let zenith = personal(&paths, "Zenith", &[]);
    apply_theme(&paths, &zenith.id, None);
    let label = appearance::load_for_edit(&paths)
        .unwrap()
        .0
        .choice()
        .builtin_wallpaper()
        .label();
    cx.executor().allow_parking();
    let (_, cx) = open(cx, &paths, backends);
    let change = |wallpaper, keep| {
        let setup = SetupEdits {
            keep: Some(keep),
            ..Default::default()
        };
        let change = AppearanceChange {
            wallpaper,
            setup,
            ..Default::default()
        };
        appearance::apply(&paths, &change).unwrap();
    };
    for (wallpaper, keep) in [
        (None, false),
        (Some(WallpaperChange::Plain(Plain::Gradient)), false),
        (Some(WallpaperChange::Plain(Plain::Solid)), true),
        (Some(WallpaperChange::Follow), true),
    ] {
        let case = format!("{wallpaper:?}, keep {keep}");
        change(wallpaper, keep);
        keypress(cx, "f5");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            cx.run_until_parked();
            let tree = assert_window_tree(cx);
            let tile = tree.find(Role::RadioButton, &format!("Wallpaper: {label}")).is_some();
            if tile && cx.debug_bounds("Picture of wallpaper/built-in").is_some() {
                break;
            }
            assert!(std::time::Instant::now() < until, "{case}: no picture");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[gpui::test]
fn customize_opens_theme_studio_on_the_theme_of_the_desktop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    apply_theme(&paths, &harbor.id, Some("harbor-west.png"));
    let attempts = Arc::new(AtomicUsize::default());
    let online = Arc::new(AtomicBool::default());
    backends.start_app = Arc::new({
        let (attempts, online) = (attempts.clone(), online.clone());
        move |args| {
            assert_eq!(args.id, "com.crowbaros.ThemeStudio.desktop");
            assert!(args.files.is_empty() && args.start_for.is_none());
            assert_eq!(args.link.as_deref(), Some("crowbar-theme-studio://harbor"));
            attempts.fetch_add(1, Ordering::SeqCst);
            if online.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(ActionError::unavailable("The launcher is not running."))
            }
        }
    });
    let (view, cx) = open(cx, &paths, backends);
    let failed = "Theme Studio did not open. Try again, or open it from the launcher.";
    click_control(cx, Role::Button, "Customize");
    visible(cx, Role::Status, failed);
    online.store(true, Ordering::SeqCst);
    keypress(cx, "ctrl-shift-e");
    assert!(assert_window_tree(cx).find(Role::Status, failed).is_none());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    appearance::library::delete_theme(&paths, &harbor.id, &harbor.version()).unwrap();
    let on_desktop = theme_on_desktop(&paths);
    notify(cx, &view);
    if on_desktop == harbor.id {
        assert!(assert_window_tree(cx).find(Role::Button, "Customize").unwrap().disabled);
        keypress(cx, "ctrl-shift-e");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }
}

#[gpui::test]
fn edits_to_the_applied_theme_are_offered_in_the_header(cx: &mut TestAppContext) {
    use appearance::library::{ColorChange, open_theme, save_theme};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    let note = "Edited since you applied it.";
    assert!(assert_window_tree(cx).find(Role::Status, note).is_none());
    let mut theme = open_theme(&paths, "nullkeel-dark").unwrap();
    let value = crowbar_theme::color::Rgb::from_color(0xff8c42);
    let role = crowbar_theme::editing::Role::Accent;
    theme.change_color(ColorChange::Set { role, value }).unwrap();
    save_theme(&paths, &theme).unwrap();
    notify(cx, &view);
    assert_ne!(palette(cx, &view).accent, value.rgb());
    for (width, height) in [(1920., 1080.), (980., 720.), (360., 560.)] {
        resize(cx, width, height);
        visible(cx, Role::Status, note);
        visible(cx, Role::Button, "Apply edits");
    }
    click_control(cx, Role::Button, "Apply edits");
    assert_eq!(palette(cx, &view).accent, value.rgb());
    assert!(!appearance::get(&paths).unwrap().theme_changed);
    assert!(assert_window_tree(cx).find(Role::Button, "Apply edits").is_none());
}

#[gpui::test]
fn a_deleted_theme_keeps_its_wallpaper_names_and_leaves_the_gallery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nullkeel-light", Some("nightwatch.png"));
    let version = paths.theme_store().get_theme("nullkeel-light").unwrap().version();
    appearance::library::delete_theme(&paths, "nullkeel-light", &version).unwrap();
    if theme_on_desktop(&paths) != "nullkeel-light" {
        appearance::undo(&paths, None).unwrap();
    }
    let (_, cx) = open(cx, &paths, backends);
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Image, "Desktop preview: Nullkeel Light · Nightwatch")
            .is_some()
    );
    assert!(tree.find(Role::RadioButton, "Theme: Nullkeel Light").is_none());
    assert!(tree.find(Role::Button, "Customize").unwrap().disabled);
    visible(
        cx,
        Role::Status,
        "You deleted this theme. It stays until you choose another.",
    );
}

#[gpui::test]
fn a_damaged_record_offers_the_reset_itself(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nord", None);
    let record = paths.theme_store().active_path();
    let healthy = fs::read(&record).unwrap();
    fs::write(&record, b"partial").unwrap();
    let (_, cx) = open(cx, &paths, backends);
    let title = "Your saved appearance cannot be read";
    for (width, height) in [(980., 720.), (360., 560.)] {
        resize(cx, width, height);
        visible(cx, Role::Heading, title);
        visible(cx, Role::Button, "Reset appearance");
        assert_eq!(cards(&assert_window_tree(cx)), 0);
    }
    click_control(cx, Role::Button, "Try again");
    visible(cx, Role::Heading, title);
    fs::write(&record, healthy).unwrap();
    click_control(cx, Role::Button, "Try again");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Heading, title).is_none());
    assert!(tree.find(Role::Status, "Active theme: Nord").is_some());
    focused(cx, Role::Tab, "Themes");

    fs::write(&record, b"partial").unwrap();
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Reset appearance");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Active theme: Nullkeel Dark").is_some());
    assert_eq!(theme_on_desktop(&paths), "nullkeel-dark");
    assert_eq!(
        fs::read(record.with_file_name("active.unreadable.json")).unwrap(),
        b"partial"
    );
}

#[gpui::test]
fn a_theme_saved_or_deleted_elsewhere_updates_a_search_in_place(cx: &mut TestAppContext) {
    use crowbar_actions::watch::AppearanceWatcher;
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (tx, rx) = std::sync::mpsc::channel();
    let _watch = AppearanceWatcher::spawn_with_catalog(paths.clone(), move |entry| tx.send(entry).is_ok()).unwrap();
    let (view, cx) = open(cx, &paths, backends);
    let observe = |cx: &mut VisualTestContext| {
        rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        notify(cx, &view);
    };
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    cx.run_until_parked();
    let empty = "No themes match “harbor”.";
    visible(cx, Role::Status, empty);
    let harbor = add_harbor(&paths);
    observe(cx);
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Theme: Harbor");
    appearance::library::delete_theme(&paths, &harbor.id, &harbor.version()).unwrap();
    observe(cx);
    visible(cx, Role::Status, empty);
    focused(cx, Role::TextInput, "Search themes");
}

#[gpui::test]
fn a_change_made_elsewhere_leaves_the_page_and_the_keyboard_where_they_are(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=60 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    let (view, cx) = open(cx, &paths, backends);
    keypress(cx, "ctrl-f");
    keypress(cx, "enter");
    keypress(cx, "pagedown");
    let before = focused_control(cx);
    let offset = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.offset());
    let position = offset(cx);
    super::tests::allow_motion(&paths);
    notify(cx, &view);
    assert_eq!((focused_control(cx), offset(cx)), (before, position));
}

#[gpui::test]
fn themes_that_share_a_name_are_told_apart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let mut twin = crowbar_theme::builtin::nullkeel_dark();
    twin.id = "nullkeel-copy".into();
    twin.colors = crowbar_theme::builtin::nord().colors;
    twin.backgrounds.clear();
    let folder = store.user_themes_dir().join(&twin.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&twin).unwrap()).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    let personal = "Nullkeel Dark (Personal · nullkeel-copy)";
    let tree = assert_window_tree(cx);
    let shipped = "Nullkeel Dark (Shipped · nullkeel-dark)";
    assert!(tree.find(Role::Status, &format!("Active theme: {shipped}")).is_some());
    search_theme(cx, "nullkeel-copy");
    focused_radio(cx, &format!("Theme: {personal}"));
    assert_eq!(theme_on_desktop(&paths), "nullkeel-copy");
}

#[gpui::test]
fn every_control_of_the_tab_is_in_view_when_the_keyboard_is_on_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nullkeel-light", None);
    let (view, cx) = open(cx, &paths, backends);
    for (width, height, text) in [
        (213., 133., 13),
        (284., 205., 13),
        (360., 560., 20),
        (640., 480., 20),
        (800., 640., 20),
        (980., 720., 13),
        (2400., 1350., 20),
    ] {
        super::tests::set(
            &paths,
            appearance::PreferenceEdits {
                text_size: TextSize::new(text),
                ..Default::default()
            },
        );
        notify(cx, &view);
        resize(cx, width, height);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.pages.wallpapers.appearance.scroll.set_offset(Default::default());
                window.focus(this.pages.wallpapers.appearance.initial_focus(), cx);
            });
        });
        cx.run_until_parked();
        let mut stops = Vec::new();
        for _ in 0..12 {
            keypress(cx, "tab");
            let (role, name) = focused_control(cx);
            if name == "Appearance" || name.starts_with("Settings pages") {
                break;
            }
            visible(cx, role, &name);
            stops.push(name);
        }
        for name in [
            UNDO,
            "Customize",
            "Generate wallpaper",
            "All wallpapers",
            "Wallpaper: Hoarfrost",
            "All themes",
            "Search themes",
            "Theme: Nullkeel Light",
        ] {
            assert!(
                stops.iter().any(|stop| stop == name),
                "{name} at {width}×{height}: {stops:?}"
            );
        }
        assert!(stops.len() <= 9, "one stop per group at {width}×{height}: {stops:?}");
    }
}

#[gpui::test]
fn the_gallery_scroll_thumb_is_legible_in_a_compact_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    resize(cx, 213., 133.);
    for query in ["nullkeel light", "nullkeel dark"] {
        search_theme(cx, query);
        cx.update(|w, cx| {
            let page = &view.read(cx).pages.wallpapers.appearance;
            let scale = w.scale_factor();
            let right = f32::from(page.scroll.bounds().right()) * scale;
            let quads = w.painted_quads();
            let thumb = quads.iter().find(|q| {
                let b = q.bounds;
                b.origin.x.0 >= right - 14. * scale
                    && b.right().0 <= right
                    && b.size.height.0 >= 20. * scale
                    && b.size.width.0 >= 4. * scale
                    && b.size.width.0 <= 9. * scale
            });
            let thumb = thumb.unwrap();
            let canvas = page.palette(&crowbar_ui::FontBook::default()).canvas;
            let ink = u32::from(gpui::rgb(canvas).blend(thumb.background.as_solid().unwrap().to_rgb())) >> 8;
            assert!(contrast_ratio(canvas, ink) >= 3., "{query}");
        });
    }
}

#[gpui::test]
fn a_saved_picture_can_be_replaced_from_another_app_while_the_page_is_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    apply_theme(&paths, &harbor.id, None);
    let (view, cx) = open(cx, &paths, backends);
    apply(
        &paths,
        &AppearanceChange {
            wallpaper: Some(WallpaperChange::Background("harbor-west.png".into())),
            ..Default::default()
        },
    );
    notify(cx, &view);
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Harbor West"));
}

#[gpui::test]
async fn pictures_arrive_from_the_cache_and_follow_the_file(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.draw_pictures = true;
    let paths = paths.with_cache_dir(dir.path().join("cache"));
    let harbor = add_harbor(&paths);
    let store = paths.theme_store();
    let file = store.resolve_background_path(&harbor, Some("harbor-east.png")).unwrap();
    apply_theme(&paths, &harbor.id, None);
    let (view, cx) = open(cx, &paths, backends);
    let shows = |bgra: [u8; 4]| {
        move |this: &mut Settings, _: &mut gpui::Context<Settings>| {
            let picture = this.pages.wallpapers.appearance.settled_picture();
            picture.is_some_and(|image| image.as_bytes(0).unwrap().starts_with(&bgra))
        }
    };
    cx.condition(&view, shows([130, 90, 75, 255])).await;
    image::RgbaImage::from_pixel(3, 2, image::Rgba([14, 45, 76, 255]))
        .save(&file)
        .unwrap();
    apply(
        &paths,
        &AppearanceChange {
            wallpaper: Some(WallpaperChange::Background("harbor-west.png".into())),
            ..Default::default()
        },
    );
    notify(cx, &view);
    cx.condition(&view, shows([130, 90, 191, 255])).await;
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    cx.condition(&view, shows([76, 45, 14, 255])).await;
}
