// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, says, tree, typed};
use crate::ui::{Action, session::Session, work::Listing};
use crowbar_actions::appearance::{
    self, AppearanceChange, WallpaperChange,
    library::{delete_theme, open_theme, save_theme},
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext};

fn two(desk: &Desk) {
    let files = [("sea.png", [20, 176, 200]), ("dune.png", [192, 120, 60])];
    desk.save("Bay", &files.map(|(name, color)| desk.picture(name, color)));
    assert_eq!(listed(desk), ["dune.png", "sea.png"]);
}

fn three(desk: &Desk) {
    let files = [
        ("a.png", [20, 176, 200]),
        ("b.png", [192, 120, 60]),
        ("c.png", [60, 20, 90]),
    ];
    let mut theme = desk.save("Bay", &files.map(|(name, color)| desk.picture(name, color)));
    for _ in 0..2 {
        theme.select(2).unwrap();
        theme = save_theme(&desk.paths, &theme).unwrap();
    }
    assert_eq!(listed(desk), ["a.png", "b.png", "c.png"]);
}

fn renamed(desk: &Desk, name: &str) {
    let mut theme = open_theme(&desk.paths, "bay").unwrap();
    theme.name = name.into();
    save_theme(&desk.paths, &theme).unwrap();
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

#[gpui::test]
fn undo_redo_and_revert_leave_the_wallpaper_chosen_in_settings(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-4");
    change(&desk, None, Some("c.png"));
    keys(cx, "ctrl-r");
    for (chord, edited) in [("ctrl-z", false), ("ctrl-shift-z", true)] {
        keys(cx, chord);
        assert_eq!(selected(&studio, cx), "c.png");
        read(&studio, cx, |s| assert_eq!(s.dirty(), edited));
    }
    click(cx, Role::Button, "Revert");
    assert_eq!(selected(&studio, cx), "c.png");
    read(&studio, cx, |s| assert!(s.unsaved().is_empty()));
    tree(cx).assert_visible(Role::Button, "Applied");
    keys(cx, "ctrl-z ctrl-shift-a");
    assert_eq!(shown(&desk).as_deref(), Some("c.png"));
    assert_eq!(listed(&desk), ["a.png", "b.png", "c.png"]);
}

#[gpui::test]
fn a_wallpaper_chosen_in_settings_unseen_before_a_save_is_followed(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-4");
    change(&desk, None, Some("c.png"));
    keys(cx, "ctrl-s");
    for chord in ["ctrl-z", "ctrl-shift-z"] {
        assert_eq!(selected(&studio, cx), "c.png");
        keys(cx, chord);
    }
    assert_eq!(listed(&desk), ["a.png", "b.png", "c.png"]);
    read(&studio, cx, |s| assert!(!s.dirty()));
}

#[gpui::test]
fn the_wallpaper_chosen_here_and_then_in_settings_is_nothing_to_save(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::Picture(2));
    tree(cx).assert_visible(Role::Button, "Save");
    change(&desk, None, Some("c.png"));
    keys(cx, "ctrl-r");
    let tree = tree(cx);
    tree.assert_visible(Role::Button, "Applied");
    assert!(tree.find(Role::Button, "Save").is_none() && tree.find(Role::Button, "Revert").is_none());
    read(&studio, cx, |s| {
        assert!(s.unsaved().is_empty());
        assert_eq!(s.session.as_ref().unwrap().steps(), (0, 0), "nothing is left to undo");
    });
    keys(cx, "ctrl-4");
    keys(cx, "ctrl-z");
    read(&studio, cx, |s| assert_eq!(s.session.as_ref().unwrap().steps(), (0, 1)));
    assert_eq!(selected(&studio, cx), "c.png");
}

#[gpui::test]
fn undo_goes_back_past_apply_when_the_desktop_answers_before_the_save_ends(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::Picture(2));
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(Action::Apply, w, cx);
            change(&desk, None, Some("c.png"));
            s.list(Listing::read(&desk.paths), cx);
        });
    });
    cx.run_until_parked();
    tree(cx).assert_visible(Role::Button, "Applied");
    keys(cx, "ctrl-z");
    assert_eq!(selected(&studio, cx), "b.png");
    tree(cx).assert_visible(Role::Button, "Apply");
}

#[gpui::test]
fn a_wallpaper_that_waits_for_apply_stays_when_the_theme_changes_elsewhere(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    let once = |cx: &mut VisualTestContext| {
        read(&studio, cx, |s| {
            let bay = |session: &&Session| session.theme.id() == Some("bay");
            assert_eq!(s.session.iter().chain(&s.kept).filter(bay).count(), 1);
            assert!(!s.dirty());
        });
    };
    press(&studio, cx, Key::Picture(0));
    renamed(&desk, "Bay two");
    keys(cx, "ctrl-r");
    once(cx);
    assert_eq!(selected(&studio, cx), "a.png");
    press(&studio, cx, Key::Picture(2));
    keys(cx, "ctrl-s");
    says(cx, "Saved. Apply to update the desktop.");
    renamed(&desk, "Bay three");
    keys(cx, "ctrl-r");
    once(cx);
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Bay three"));
    assert_eq!(selected(&studio, cx), "c.png");
    click(cx, Role::Button, "Apply");
    assert_eq!(shown(&desk).as_deref(), Some("c.png"));
}

#[gpui::test]
fn removing_a_wallpaper_goes_back_to_the_one_on_the_desktop(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), None);
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::Picture(2));
    keys(cx, "delete");
    assert_eq!(selected(&studio, cx), "a.png");
    assert!(tree(cx).assert_visible(Role::RadioButton, "A").focused);
    keys(cx, "ctrl-s");
    assert_eq!(listed(&desk), ["a.png", "b.png"]);
    keys(cx, "ctrl-shift-a");
    assert_eq!(shown(&desk).as_deref(), Some("a.png"));
}
