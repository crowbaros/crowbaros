// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, says, tree, typed};
use crate::ui::{
    Action,
    session::Session,
    work::{Job, Listing},
};
use crowbar_actions::appearance::{
    self, AppearanceChange, WallpaperAddArgs, WallpaperChange,
    library::{PictureUse, WorkingTheme, delete_theme, open_theme, save_theme},
};
use crowbar_theme::{
    store::SavedAppearance,
    wallpaper::{Dim, Fit, Plain, SetupEdits},
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};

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
    appearance::set_personal_wallpaper(&desk.paths, &revision, (1, 1), 1, 1, &[7; 4]).unwrap();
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

pub(super) fn put(desk: &Desk, wallpaper: WallpaperChange) -> SavedAppearance {
    let change = AppearanceChange {
        wallpaper: Some(wallpaper),
        ..Default::default()
    };
    appearance::apply(&desk.paths, &change).unwrap();
    desk.store.display_appearance().unwrap()
}

fn set_up(desk: &Desk, setup: SetupEdits) {
    let change = AppearanceChange {
        setup,
        ..Default::default()
    };
    appearance::apply(&desk.paths, &change).unwrap();
}

fn own(desk: &Desk) -> WallpaperChange {
    let path = desk.picture("misty-coast.png", [90, 60, 140]);
    let added = WallpaperAddArgs { path, generated: false };
    WallpaperChange::Picture(appearance::add_wallpaper(&desk.paths, &added).unwrap())
}

fn chosen(cx: &mut VisualTestContext) -> Vec<String> {
    let chosen = |item: &&crowbar_ui::TreeControl| item.role == Role::RadioButton && item.selected == Some(true);
    let tree = tree(cx);
    let names = ["Dune", "Sea"];
    let tiles = tree
        .controls
        .iter()
        .filter(chosen)
        .filter(|item| names.contains(&item.name.as_str()));
    tiles.map(|item| item.name.clone()).collect()
}

#[gpui::test]
fn a_wallpaper_from_elsewhere_stays_until_one_of_the_theme_is_chosen(cx: &mut TestAppContext) {
    let gradient = WallpaperChange::Plain(Plain::Gradient);
    for (picture, note) in [
        (None, "The desktop keeps its gradient."),
        (Some(()), "The desktop keeps “Misty coast”."),
    ] {
        let desk = Desk::new();
        two(&desk);
        change(&desk, Some("bay"), None);
        let before = put(&desk, picture.map_or(gradient.clone(), |()| own(&desk)));
        let (studio, cx) = desk.open(cx);
        assert!(chosen(cx).is_empty());
        tree(cx).assert_visible(Role::Button, "Applied");
        assert!(reads(cx, note));
        for name in ["Use its colors", "Remove"] {
            assert!(tree(cx).assert_visible(Role::Button, name).disabled, "{name}");
        }
        keys(cx, "ctrl-4 ctrl-shift-a");
        let after = desk.store.display_appearance().unwrap();
        assert_eq!(
            (after.wallpaper(), after.wallpaper_info()),
            (before.wallpaper(), before.wallpaper_info())
        );
        assert_eq!(listed(&desk), ["dune.png", "sea.png"]);
        press(&studio, cx, Key::Picture(0));
        assert_eq!(chosen(cx), ["Dune"]);
        assert!(!reads(cx, note));
        tree(cx).assert_visible(Role::Button, "Apply");
        keys(cx, "ctrl-z");
        assert!(chosen(cx).is_empty());
        tree(cx).assert_visible(Role::Button, "Applied");
        keys(cx, "ctrl-shift-z ctrl-shift-a");
        let after = desk.store.display_appearance().unwrap();
        assert_eq!(after.background(), Some("dune.png"));
        assert_eq!((after.wallpaper().plain, &after.wallpaper().source), (None, &None));
        tree(cx).assert_visible(Role::Button, "Applied");
        keys(cx, "ctrl-z");
        assert_eq!(chosen(cx), ["Dune"], "the desktop has it now");
    }
}

pub(super) fn reads(cx: &mut VisualTestContext, words: &str) -> bool {
    tree(cx).controls.iter().any(|item| item.name.contains(words))
}

#[gpui::test]
fn a_copy_and_a_new_theme_say_which_wallpaper_applying_them_shows(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    put(&desk, own(&desk));
    let (studio, cx) = desk.open(cx);
    assert!(chosen(cx).is_empty());
    keys(cx, "ctrl-d");
    assert_eq!(
        chosen(cx),
        ["Dune"],
        "only the applied theme keeps a picture from elsewhere"
    );
    let solid = put(&desk, WallpaperChange::Plain(Plain::Solid));
    keys(cx, "escape ctrl-r");
    choose(&studio, cx, "bay");
    keys(cx, "ctrl-d");
    assert!(chosen(cx).is_empty(), "a solid color stays with every theme");
    keys(cx, "ctrl-shift-a");
    let after = desk.store.display_appearance().unwrap();
    assert_eq!((after.theme_id(), after.wallpaper()), ("bay-copy", solid.wallpaper()));
}

fn keep(desk: &Desk, on: bool) {
    let keep = Some(on);
    set_up(
        desk,
        SetupEdits {
            keep,
            ..Default::default()
        },
    );
}

#[gpui::test]
fn a_wallpaper_kept_on_a_trip_to_another_theme_is_the_selected_one_again(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), Some("sea.png"));
    keep(&desk, true);
    change(&desk, Some("nord"), None);
    change(&desk, Some("bay"), None);
    keep(&desk, false);
    let (_studio, cx) = desk.open(cx);
    assert_eq!(chosen(cx), ["Sea"]);
    assert!(!reads(cx, "The desktop keeps"));
    tree(cx).assert_visible(Role::Button, "Applied");
    click(cx, Role::Button, "Remove");
    assert_eq!(chosen(cx), ["Dune"]);
    keys(cx, "ctrl-shift-a");
    assert_eq!(shown(&desk).as_deref(), Some("dune.png"));
    assert_eq!(listed(&desk), ["dune.png"]);
}

#[gpui::test]
fn a_new_theme_leaves_a_plain_wallpaper_unless_a_picture_was_chosen_in_it(cx: &mut TestAppContext) {
    let note = "The desktop keeps its gradient.";
    for chooses in [false, true] {
        let desk = Desk::new();
        two(&desk);
        change(&desk, Some("bay"), None);
        let (studio, cx) = desk.open(cx);
        keys(cx, "ctrl-d");
        assert_eq!(chosen(cx), ["Dune"]);
        if chooses {
            press(&studio, cx, Key::Picture(1));
        }
        let gradient = put(&desk, WallpaperChange::Plain(Plain::Gradient));
        keys(cx, "escape ctrl-r");
        let selected: &[&str] = if chooses { &["Sea"] } else { &[] };
        assert_eq!(chosen(cx), selected);
        assert_eq!(reads(cx, note), !chooses);
        press(&studio, cx, Key::Picture(0));
        click(cx, Role::Button, "Remove");
        assert!(chosen(cx).is_empty(), "nobody chose the one that is left");
        keys(cx, "ctrl-z");
        assert_eq!(chosen(cx), ["Dune"]);
        keys(cx, "ctrl-z");
        assert_eq!(chosen(cx), selected);
        keys(cx, "ctrl-shift-a");
        let after = desk.store.display_appearance().unwrap();
        assert_eq!(after.theme_id(), "bay-copy");
        if chooses {
            assert_eq!((after.background(), after.wallpaper().plain), (Some("sea.png"), None));
        } else {
            assert_eq!(after.wallpaper(), gradient.wallpaper());
        }
        tree(cx).assert_visible(Role::Button, "Applied");
    }
}

#[gpui::test]
fn undoing_a_removal_in_a_new_theme_chooses_no_wallpaper(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (_studio, cx) = desk.open(cx);
    keys(cx, "ctrl-d");
    click(cx, Role::Button, "Remove");
    assert_eq!(chosen(cx), ["Sea"]);
    keys(cx, "escape ctrl-z");
    assert_eq!(chosen(cx), ["Dune"]);
    put(&desk, WallpaperChange::Plain(Plain::Gradient));
    keys(cx, "ctrl-r");
    assert!(chosen(cx).is_empty());
}

fn arrive(desk: &Desk, studio: &Entity<crate::ui::Studio>, cx: &mut VisualTestContext) {
    let mut source = WorkingTheme::blank();
    for (name, color) in [("late.png", [90, 7, 230]), ("later.png", [7, 90, 230])] {
        let file = desk.picture(name, color);
        source.picture(&desk.paths, &file, PictureUse::Add).unwrap();
    }
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            let session = s.session.as_mut().unwrap();
            let mut theme = session.theme.clone();
            theme.add_pictures(&desk.paths, source.pictures().to_vec()).unwrap();
            assert!(session.show(theme).unwrap());
            s.follow_edit(w, cx);
        });
    });
}

#[gpui::test]
fn bringing_back_every_removed_wallpaper_leaves_the_theme_as_it_was_opened(cx: &mut TestAppContext) {
    for (comes_later, reverts) in [(false, false), (false, true), (true, false), (true, true)] {
        let desk = Desk::new();
        three(&desk);
        change(&desk, Some("bay"), Some("b.png"));
        let (studio, cx) = desk.open(cx);
        for _ in 0..3 {
            press(&studio, cx, Key::Picture(0));
            click(cx, Role::Button, "Remove");
        }
        if comes_later {
            arrive(&desk, &studio, cx);
        }
        if reverts {
            click(cx, Role::Button, "Revert");
        } else {
            while read(&studio, cx, |s| s.session.as_ref().unwrap().can_step(true)) {
                cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Undo, w, cx)));
            }
        }
        assert_eq!(selected(&studio, cx), "b.png");
        read(&studio, cx, |s| {
            assert!(!s.dirty() && !s.theme().unwrap().chose_wallpaper());
        });
        tree(cx).assert_visible(Role::Button, "Applied");
        let gradient = put(&desk, WallpaperChange::Plain(Plain::Gradient));
        keys(cx, "ctrl-r");
        let none = read(&studio, cx, |s| s.theme().unwrap().selected().is_none());
        assert!(none, "nobody chose the wallpaper that came back");
        keys(cx, "ctrl-shift-a");
        let after = desk.store.display_appearance().unwrap();
        assert_eq!(after.wallpaper(), gradient.wallpaper());
        assert_eq!(listed(&desk), ["a.png", "b.png", "c.png"]);
    }
}

#[gpui::test]
fn the_wallpaper_left_by_removals_is_saved_first_and_gives_way_to_a_gradient(cx: &mut TestAppContext) {
    let desk = Desk::new();
    three(&desk);
    change(&desk, Some("bay"), Some("b.png"));
    let (studio, cx) = desk.open(cx);
    click(cx, Role::Button, "Remove");
    assert_eq!(selected(&studio, cx), "c.png");
    keys(cx, "ctrl-s");
    assert_eq!(listed(&desk), ["c.png", "a.png"]);
    assert_eq!(selected(&studio, cx), "c.png");

    click(cx, Role::Button, "Remove");
    let more = desk.picture("more.png", [9, 200, 90]);
    cx.update(|w, cx| studio.update(cx, |s, cx| s.run(Job::AddPictures(vec![more]), w, cx)));
    cx.run_until_parked();
    assert_eq!(selected(&studio, cx), "more.png");
    click(cx, Role::Button, "Remove");
    assert_eq!(selected(&studio, cx), "a.png");
    let gradient = put(&desk, WallpaperChange::Plain(Plain::Gradient));
    keys(cx, "ctrl-r");
    keys(cx, "ctrl-shift-a");
    let after = desk.store.display_appearance().unwrap();
    assert_eq!(after.wallpaper(), gradient.wallpaper());
}

#[gpui::test]
fn undo_past_applied_wallpapers_that_arrived_chooses_none(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (studio, cx) = desk.open(cx);
    arrive(&desk, &studio, cx);
    keys(cx, "ctrl-shift-a");
    let came = listed(&desk)[2].clone();
    change(&desk, None, Some(&came));
    keys(cx, "ctrl-r");
    assert_eq!(selected(&studio, cx), came);
    keys(cx, "ctrl-z");
    assert_eq!(chosen(cx), ["Dune"]);
    let gradient = put(&desk, WallpaperChange::Plain(Plain::Gradient));
    keys(cx, "ctrl-r");
    assert!(chosen(cx).is_empty());
    keys(cx, "ctrl-shift-a");
    let after = desk.store.display_appearance().unwrap();
    assert_eq!(after.wallpaper(), gradient.wallpaper());
    assert_eq!(listed(&desk), ["dune.png", "sea.png"]);
}

#[gpui::test]
fn a_new_theme_saved_before_it_sees_a_plain_wallpaper_leaves_it_alone(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (_studio, cx) = desk.open(cx);
    keys(cx, "ctrl-d");
    let gradient = put(&desk, WallpaperChange::Plain(Plain::Gradient));
    keys(cx, "escape ctrl-s ctrl-r");
    assert!(chosen(cx).is_empty());
    keys(cx, "ctrl-shift-a");
    let after = desk.store.display_appearance().unwrap();
    assert_eq!(
        (after.theme_id(), after.wallpaper()),
        ("bay-copy", gradient.wallpaper())
    );
}

#[gpui::test]
fn a_picture_of_the_persons_stays_theirs_when_the_theme_has_it_too(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save(
        "Bay",
        &[
            desk.picture("sea.png", [90, 60, 140]),
            desk.picture("dune.png", [192, 120, 60]),
        ],
    );
    change(&desk, Some("bay"), None);
    put(&desk, own(&desk));
    let before = desk.store.display_appearance().unwrap();
    let (studio, cx) = desk.open(cx);
    assert!(chosen(cx).is_empty() && reads(cx, "The desktop keeps “Misty coast”."));
    tree(cx).assert_visible(Role::Button, "Applied");
    press(&studio, cx, Key::Picture(1));
    click(cx, Role::Button, "Remove");
    keys(cx, "ctrl-shift-a");
    assert_eq!(listed(&desk), ["dune.png"]);
    let after = desk.store.display_appearance().unwrap();
    assert_eq!(after.wallpaper(), before.wallpaper());
    assert_eq!(after.wallpaper_info(), before.wallpaper_info());
}

#[gpui::test]
fn the_preview_places_dims_and_fills_as_the_desktop_does(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    let (_, cx) = desk.open(cx);
    assert!(cx.debug_bounds("Sample picture").is_some());
    set_up(
        &desk,
        SetupEdits {
            fit: Some(Fit::Fit),
            dim: Dim::new(40),
            ..Default::default()
        },
    );
    keys(cx, "ctrl-r");
    let shown = cx.debug_bounds("Placed picture").unwrap().size;
    assert!(shown.width > px(100.) && (shown.width / shown.height - 32. / 18.).abs() < 0.02);
    let dimmed = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            w.painted_quads().iter().any(|quad| {
                let fill = quad.background.as_solid();
                fill.is_some_and(|fill| (fill.a - 0.4).abs() < 0.01 && fill.l < 0.01)
            })
        })
    };
    assert!(dimmed(cx));
    set_up(
        &desk,
        SetupEdits {
            fit: Some(Fit::Center),
            dim: Dim::new(0),
            ..Default::default()
        },
    );
    keys(cx, "ctrl-r");
    let small = cx.debug_bounds("Placed picture").unwrap().size;
    assert!(small.width < px(32.), "{small:?} is its own size on a display of 1920");
    assert!(!dimmed(cx));
    put(&desk, WallpaperChange::Plain(Plain::Gradient));
    keys(cx, "ctrl-r");
    assert!(cx.debug_bounds("Placed picture").is_none());
    let colors = desk.store.get_theme("bay").unwrap().colors;
    let fill = crowbar_ui::ground_fill(Plain::Gradient.ground(&colors));
    cx.update(|w, _| assert!(w.painted_quads().iter().any(|quad| quad.background == fill)));
}

#[gpui::test]
fn your_wallpapers_lists_every_picture_once_by_its_name(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    two(&desk);
    let shared = desk.picture("sea.png", [20, 176, 200]);
    let fjord = desk.picture("fjord.png", [20, 60, 90]);
    desk.save("Reef", std::slice::from_ref(&fjord));
    desk.save("Coast", &[fjord, shared]);
    own(&desk);
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Theme("bay".into())));
    keys(cx, "ctrl-shift-w");
    let shown = |cx: &mut VisualTestContext| {
        let tree = tree(cx);
        let tiles = tree.controls.iter().filter(|item| item.name.starts_with("Add "));
        let mut tiles: Vec<_> = tiles
            .map(|item| (item.name.clone(), item.value.clone().unwrap_or_default()))
            .collect();
        tiles.sort();
        tiles
    };
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let every = shown(cx);
    let mut names: Vec<_> = every.iter().map(|(name, _)| name).collect();
    names.dedup();
    assert_eq!(names.len(), every.len());
    for tile in [
        pair("Add Fjord", "Coast and Reef"),
        pair("Add Misty coast", "Your image"),
    ] {
        assert!(every.contains(&tile), "{every:?}");
    }
    assert!(!every.iter().any(|(name, _)| name == "Add Sea" || name == "Add Dune"));
    typed(cx, "reef fjord");
    assert_eq!(shown(cx), [pair("Add Fjord", "Coast and Reef")]);
    keys(cx, "ctrl-a");
    typed(cx, "misty");
    keys(cx, "down enter");
    keys(cx, "escape");
    read(&studio, cx, |s| {
        let names: Vec<_> = s
            .theme()
            .unwrap()
            .pictures()
            .iter()
            .map(|item| item.name().to_owned())
            .collect();
        assert_eq!(names, ["dune.png", "sea.png", "misty-coast.png"]);
    });
    assert_eq!(selected(&studio, cx), "misty-coast.png");
}

#[gpui::test]
fn a_picture_of_any_shape_stays_in_its_tile(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let desk = Desk::new();
    two(&desk);
    let path = desk.dir.path().join("tall.png");
    image::RgbImage::from_pixel(20, 90, image::Rgb([90, 60, 140]))
        .save(&path)
        .unwrap();
    appearance::add_wallpaper(&desk.paths, &WallpaperAddArgs { path, generated: false }).unwrap();
    let (_, cx) = desk.launch(cx, Some(crate::Open::Theme("bay".into())));
    keys(cx, "ctrl-shift-w");
    typed(cx, "tall");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while cx.debug_bounds("Wallpaper picture").is_none() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    let wide = |cx: &mut VisualTestContext, what| {
        let shown = cx.debug_bounds(what).unwrap().size;
        assert!((shown.width / shown.height - 16. / 9.).abs() < 0.02, "{what} {shown:?}");
    };
    wide(cx, "Wallpaper picture");
    keys(cx, "down enter");
    keys(cx, "escape");
    wide(cx, "Tile picture");
}

#[gpui::test]
fn undoing_in_a_copy_of_a_deleted_theme_keeps_a_wallpaper_selected(cx: &mut TestAppContext) {
    let desk = Desk::new();
    two(&desk);
    change(&desk, Some("bay"), None);
    put(&desk, own(&desk));
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-4 ctrl-3");
    let version = desk.store.get_theme("bay").unwrap().version();
    delete_theme(&desk.paths, "bay", &version).unwrap();
    appearance::undo(&desk.paths, None).unwrap();
    keys(cx, "ctrl-r");
    click(cx, Role::Button, "Edit a copy");
    keys(cx, "escape");
    for _ in 0..3 {
        assert_eq!(chosen(cx), ["Dune"]);
        cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::Undo, w, cx)));
    }
}
