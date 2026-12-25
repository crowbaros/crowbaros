// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, says, tree, typed};
use crowbar_actions::appearance::{self, AppearanceChange, WallpaperChange, library::delete_theme};
use gpui::{Entity, Role, TestAppContext, VisualTestContext};

fn two(desk: &Desk) {
    let files = [("sea.png", [20, 176, 200]), ("dune.png", [192, 120, 60])];
    desk.save("Bay", &files.map(|(name, color)| desk.picture(name, color)));
    assert_eq!(listed(desk), ["dune.png", "sea.png"]);
}

fn listed(desk: &Desk) -> Vec<String> {
    desk.store.get_theme("bay").unwrap().backgrounds
}

fn change(desk: &Desk, theme: Option<&str>, wallpaper: Option<&str>) {
    let change = AppearanceChange {
        theme: theme.map(str::to_owned),
        wallpaper: wallpaper.map(|name| WallpaperChange::Background(name.into())),
        ..Default::default()
    };
    appearance::apply(&desk.paths, &change).unwrap();
}

fn shown(desk: &Desk) -> Option<String> {
    let desktop = desk.store.display_appearance().unwrap();
    desktop.background().map(str::to_owned)
}

fn selected(studio: &Entity<crate::ui::Studio>, cx: &mut VisualTestContext) -> String {
    read(studio, cx, |s| s.theme().unwrap().wallpaper().unwrap().to_owned())
}

#[gpui::test]
fn a_wallpaper_chosen_and_saved_waits_to_be_applied(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    desk.save("Cove", &[]);
    change(&desk, Some("bay"), None);
    let (studio, cx) = desk.open(cx);
    tree(cx).assert_visible(Role::Button, "Applied");
    press(&studio, cx, Key::Picture(1));
    keys(cx, "ctrl-s");
    says(cx, "Saved. Apply to update the desktop.");
    assert_eq!(listed(&desk), ["sea.png", "dune.png"]);
    assert_eq!(shown(&desk).as_deref(), Some("dune.png"));
    assert!(!appearance::get(&desk.paths).unwrap().theme_changed);
    tree(cx).assert_visible(Role::Button, "Apply");
    assert!(tree(cx).assert_visible(Role::RadioButton, "Sea").focused);
    choose(&studio, cx, "cove");
    for _ in 0..2 {
        let row = tree(cx).assert_visible(Role::ListBoxOption, "Bay").clone();
        let facts = row.value.unwrap();
        assert!(facts.contains("not yet as it is here") && !facts.contains("Unsaved"));
        choose(&studio, cx, "bay");
        assert_eq!(selected(&studio, cx), "sea.png");
    }
    keys(cx, "ctrl-shift-a");
    assert_eq!(shown(&desk).as_deref(), Some("sea.png"));
    tree(cx).assert_visible(Role::Button, "Applied");
    let row = tree(cx).assert_visible(Role::ListBoxOption, "Bay").clone();
    assert!(!row.value.unwrap().contains("not yet"));
}

#[gpui::test]
fn a_theme_opens_on_the_wallpaper_the_desktop_has_and_the_first_can_be_applied(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), Some("sea.png"));
    let (studio, cx) = desk.open(cx);
    assert_eq!(selected(&studio, cx), "sea.png");
    tree(cx).assert_visible(Role::Button, "Applied");
    keys(cx, "ctrl-4 ctrl-s ctrl-shift-a");
    assert_eq!(listed(&desk), ["dune.png", "sea.png"]);
    assert_eq!(shown(&desk).as_deref(), Some("sea.png"));
    press(&studio, cx, Key::Picture(0));
    read(&studio, cx, |s| assert!(!s.dirty()));
    click(cx, Role::Button, "Apply");
    assert_eq!(shown(&desk).as_deref(), Some("dune.png"));
    tree(cx).assert_visible(Role::Button, "Applied");
    keys(cx, "ctrl-z");
    assert_eq!(selected(&studio, cx), "sea.png");
    keys(cx, "ctrl-shift-a");
    assert_eq!(shown(&desk).as_deref(), Some("sea.png"));
}

#[gpui::test]
fn a_wallpaper_chosen_in_settings_is_followed_unless_another_was_chosen_here(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (studio, cx) = desk.open(cx);
    change(&desk, None, Some("sea.png"));
    keys(cx, "ctrl-r");
    assert_eq!(selected(&studio, cx), "sea.png");
    tree(cx).assert_visible(Role::Button, "Applied");
    keys(cx, "ctrl-3");
    change(&desk, None, Some("dune.png"));
    keys(cx, "ctrl-r");
    assert_eq!(selected(&studio, cx), "dune.png");
    keys(cx, "ctrl-s");
    assert_eq!(listed(&desk), ["dune.png", "sea.png"]);
    press(&studio, cx, Key::Picture(1));
    keys(cx, "ctrl-r");
    assert_eq!(selected(&studio, cx), "sea.png");
    tree(cx).assert_visible(Role::Button, "Apply");
}

#[gpui::test]
fn an_added_wallpaper_is_applied_unless_a_picture_is_pinned(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&desk.picture("fern.png", [20, 120, 40])));
    keys(cx, "ctrl-s");
    says(cx, "Saved. Apply to update the desktop.");
    click(cx, Role::Button, "Apply");
    assert_eq!(shown(&desk).as_deref(), Some("fern.png"));
    let (revision, _) = appearance::load_for_edit(&desk.paths).unwrap();
    appearance::set_personal_wallpaper(&desk.paths, &revision, 1, 1, &[7; 4]).unwrap();
    keys(cx, "ctrl-r");
    press(&studio, cx, Key::Picture(1));
    keys(cx, "ctrl-s");
    says(cx, "Saved.");
    tree(cx).assert_visible(Role::Button, "Applied");
    let before = desk.store.display_appearance().unwrap();
    keys(cx, "ctrl-shift-a");
    assert_eq!(desk.store.display_appearance().unwrap(), before);
}

#[gpui::test]
fn a_picture_renamed_by_a_save_keeps_that_name_after_edits_made_meanwhile(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), Some("sea.png"));
    let version = desk.store.get_theme("bay").unwrap().version();
    delete_theme(&desk.paths, "bay", &version).unwrap();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&desk.picture("sea.png", [90, 20, 20])));
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.save(false, w, cx);
            s.edit(None, |theme| theme.restudy(crowbar_theme::extract::Study::Vivid), w, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(listed(&desk), ["sea-2.png"]);
    read(&studio, cx, |s| assert!(s.dirty()));
    for chord in ["ctrl-s", "ctrl-z", "ctrl-s"] {
        keys(cx, chord);
        assert_eq!(listed(&desk), ["sea-2.png"], "{chord}");
        assert_eq!(selected(&studio, cx), "sea-2.png");
    }
}
