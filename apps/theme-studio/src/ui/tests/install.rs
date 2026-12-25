// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, says, tree, typed};
use gpui::{Role, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn package(desk: &Desk) -> PathBuf {
    let bundle = desk.dir.path().join("package");
    fs::create_dir_all(&bundle).unwrap();
    let file = bundle.join("theme.json");
    let source = include_str!("../../../../../libs/crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json");
    fs::write(&file, source).unwrap();
    file
}

fn revise(file: &Path) {
    let mut source: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    source["version"] = "2.0.0".into();
    source["variants"]["dark"]["colors"]["accent"] = "#ffb454".into();
    fs::write(file, serde_json::to_vec(&source).unwrap()).unwrap();
}

fn review(cx: &mut VisualTestContext, file: &Path) {
    keys(cx, "ctrl-i");
    keys(cx, "enter");
    pick(cx, Some(file));
}

fn update(cx: &mut VisualTestContext, file: &Path) {
    keys(cx, "ctrl-u");
    click(cx, Role::Button, "Choose update…");
    pick(cx, Some(file));
}

fn accent(desk: &Desk) -> u32 {
    desk.store.get_theme("harbor").unwrap().colors.accent
}

#[gpui::test]
fn a_theme_folder_is_reviewed_before_it_joins_the_library(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = package(&desk);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    review(cx, &file);
    tree(cx).assert_visible(Role::AlertDialog, "Install “Harbor”?");
    for words in ["1.0.0", "harbor", "0 readability warnings", "SHA-256"] {
        says(cx, words);
    }
    keys(cx, "enter");
    assert!(desk.store.get_theme("harbor").is_none());
    assert!(tree(cx).assert_visible(Role::Button, "Choose file…").focused);
    keys(cx, "enter");
    pick(cx, Some(&file));
    keys(cx, "tab enter");
    says(cx, "Installed “Harbor”.");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("harbor"));
        assert_eq!(s.kept[0].theme.name, "Bay");
        assert!(s.page.is_none());
    });
    review(cx, &file);
    tree(cx).assert_visible(Role::AlertDialog, "Install “Harbor” as “harbor-2”?");
    fs::write(file.parent().unwrap().join("LICENSE"), "Check attribution").unwrap();
    keys(cx, "tab enter");
    says(cx, "The theme changed. Review it again.");
    assert!(desk.store.get_theme("harbor-2").is_none());
    desk.untouched();
}

#[gpui::test]
fn versions_are_compared_accepted_pinned_and_rolled_back_apart_from_the_desktop(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = package(&desk);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    press(&studio, cx, Key::More);
    assert!(tree(cx).find(Role::MenuItem, "Versions…").is_none());
    keys(cx, "escape");
    review(cx, &file);
    keys(cx, "tab enter");
    keys(cx, "ctrl-shift-a");
    let applied = desk.store.display_appearance().unwrap();
    assert_eq!(applied.theme_id(), "harbor");
    revise(&file);
    update(cx, &file);
    for words in ["1.0.0", "2.0.0", "#ffb454", "SHA-256"] {
        says(cx, words);
    }
    keys(cx, "escape");
    assert_eq!(accent(&desk), 0x8edced);
    update(cx, &file);
    click(cx, Role::Button, "Accept update");
    says(cx, "Updated. Apply to update the desktop.");
    assert_eq!(accent(&desk), 0xffb454);
    assert_eq!(desk.store.display_appearance().unwrap(), applied);
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().colors().accent, 0xffb454);
        assert!(!s.superseded() && !s.is_applied());
    });
    keys(cx, "ctrl-u");
    click(cx, Role::Button, "Pin this version…");
    click(cx, Role::Button, "Pin version");
    assert!(desk.store.installation("harbor").unwrap().selection.pinned);
    keys(cx, "ctrl-u");
    assert!(tree(cx).find(Role::Button, "Roll back…").is_none());
    click(cx, Role::Button, "Unpin…");
    click(cx, Role::Button, "Unpin version");
    keys(cx, "ctrl-u");
    click(cx, Role::Button, "Roll back…");
    click(cx, Role::Button, "Roll back");
    assert_eq!(accent(&desk), 0x8edced);
    assert_eq!(desk.store.display_appearance().unwrap(), applied);
}

#[gpui::test]
fn an_update_keeps_unsaved_edits_and_a_changed_package_needs_another_look(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = package(&desk);
    let (studio, cx) = desk.open(cx);
    review(cx, &file);
    keys(cx, "tab enter");
    keys(cx, "ctrl-4");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    revise(&file);
    update(cx, &file);
    fs::write(file.parent().unwrap().join("LICENSE"), "different").unwrap();
    click(cx, Role::Button, "Accept update");
    says(cx, "Review again");
    assert_eq!(accent(&desk), 0x8edced);
    keys(cx, "escape");
    update(cx, &file);
    click(cx, Role::Button, "Accept update");
    assert_eq!(accent(&desk), 0xffb454);
    read(&studio, cx, |s| {
        assert!(s.dirty() && s.superseded());
        assert_eq!(s.theme().unwrap().colors(), edited);
    });
    click(cx, Role::Button, "Edit a copy");
    typed(cx, "Mine");
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("mine").unwrap().colors, edited);
    desk.untouched();
}

#[gpui::test]
fn an_update_that_changes_only_a_picture_can_be_applied(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = package(&desk);
    let art = file.parent().unwrap().join("wallpapers");
    fs::create_dir(&art).unwrap();
    let paint = |color| {
        image::RgbImage::from_pixel(12, 8, image::Rgb(color))
            .save(art.join("sea.png"))
            .unwrap();
    };
    paint([80, 140, 192]);
    let mut source: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    source["wallpapers"] = serde_json::json!({"sea":{"file":"sea.png"}});
    source["variants"]["dark"]["wallpapers"] = serde_json::json!(["sea"]);
    fs::write(&file, serde_json::to_vec(&source).unwrap()).unwrap();
    let (studio, cx) = desk.open(cx);
    review(cx, &file);
    keys(cx, "tab enter");
    keys(cx, "ctrl-shift-a");
    tree(cx).assert_visible(Role::Button, "Applied");
    let shown = || {
        desk.store
            .display_appearance()
            .unwrap()
            .wallpaper_bytes(&desk.store)
            .unwrap()
    };
    let before = shown();
    paint([199, 180, 72]);
    update(cx, &file);
    says(cx, "Changed wallpapers/sea.png");
    click(cx, Role::Button, "Accept update");
    assert_eq!(shown(), before);
    read(&studio, cx, |s| assert!(!s.is_applied()));
    click(cx, Role::Button, "Apply");
    assert_ne!(shown(), before);
    tree(cx).assert_visible(Role::Button, "Applied");
}

#[gpui::test]
fn an_update_of_the_package_whose_other_theme_is_in_use_says_to_apply_it(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let file = package(&desk);
    let change = |edit: fn(&mut serde_json::Value)| {
        let mut source = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        edit(&mut source);
        fs::write(&file, serde_json::to_vec(&source).unwrap()).unwrap();
    };
    change(|source| source["variants"]["night"] = source["variants"]["dark"].clone());
    let (studio, cx) = desk.open(cx);
    review(cx, &file);
    keys(cx, "tab enter");
    choose(&studio, cx, "harbor-night");
    keys(cx, "ctrl-shift-a");
    assert_eq!(desk.store.display_appearance().unwrap().theme_id(), "harbor-night");
    choose(&studio, cx, "harbor");
    change(|source| {
        source["version"] = "2.0.0".into();
        source["variants"]["night"]["colors"]["accent"] = "#ffb454".into();
    });
    update(cx, &file);
    click(cx, Role::Button, "Accept update");
    says(cx, "Updated. Apply to update the desktop.");
    choose(&studio, cx, "harbor-night");
    tree(cx).assert_visible(Role::Button, "Apply");
}
