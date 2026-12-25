// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, resize, says, tree, typed};
use crate::ui::library::RowId;
use crowbar_actions::appearance::{
    self, AppearanceChange,
    library::{open_theme, save_theme},
};
use crowbar_theme::{Appearance, builtin};
use gpui::{Focusable, Role, TestAppContext};

fn apply(desk: &Desk, id: &str) {
    let change = AppearanceChange {
        theme: Some(id.into()),
        ..Default::default()
    };
    appearance::apply(&desk.paths, &change).unwrap();
}

#[gpui::test]
fn the_window_opens_on_the_theme_the_desktop_shows(cx: &mut TestAppContext) {
    let desk = Desk::new();
    apply(&desk, "nord");
    let (studio, cx) = desk.open(cx);
    let shown = tree(cx);
    assert_eq!(shown.window_title.as_deref(), Some("Nord — Theme Studio"));
    let row = shown.assert_visible(Role::ListBoxOption, "Nord");
    assert_eq!(row.selected, Some(true));
    assert!(row.value.as_ref().unwrap().contains("On the desktop"));
    assert!(shown.assert_visible(Role::Button, "Applied").disabled);
    for gone in ["Save", "Revert", "Apply"] {
        assert!(shown.find(Role::Button, gone).is_none(), "{gone}");
    }
    read(&studio, cx, |s| assert!(s.is_applied() && !s.dirty()));
}

#[gpui::test]
fn a_launch_opens_what_it_names_or_says_why_it_cannot(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let picture = desk.picture("Cloud bank.png", [41, 152, 209]);
    let (_, cx) = desk.launch(cx, Some(crate::Open::Theme("gruvbox-dark".into())));
    assert_eq!(tree(cx).window_title.as_deref(), Some("Gruvbox Dark — Theme Studio"));
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Picture(picture)));
    read(&studio, cx, |s| {
        let theme = s.theme().unwrap();
        assert!(theme.id().is_none() && s.dirty());
        assert_eq!(theme.accent.rgb(), 0x2998d1);
        assert_eq!(theme.pictures().len(), 1);
    });
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Theme("missing".into())));
    says(cx, "Theme not found.");
    read(&studio, cx, |s| assert!(s.session.is_none()));
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Picture("/nowhere/sea.png".into())));
    read(&studio, cx, |s| assert!(s.error && s.session.is_none()));
    desk.untouched();
}

#[gpui::test]
fn any_theme_opens_at_once_and_unsaved_work_waits_until_it_is_opened_again(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    keys(cx, "ctrl-4");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    click(cx, Role::ListBoxOption, "Gruvbox Dark");
    read(&studio, cx, |s| {
        assert!(s.question.is_none() && !s.dirty());
        assert_eq!(s.theme().unwrap().id(), Some("gruvbox-dark"));
    });
    let nord = tree(cx).assert_visible(Role::ListBoxOption, "Nord").clone();
    assert!(nord.value.unwrap().contains("Unsaved changes"));
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    choose(&studio, cx, "nord");
    read(&studio, cx, |s| {
        assert!(s.dirty());
        assert_eq!(s.theme().unwrap().colors(), edited);
    });
    keys(cx, "ctrl-z");
    read(&studio, cx, |s| {
        assert!(!s.dirty());
        assert_eq!(s.theme().unwrap().colors(), builtin::nord().colors);
    });
    click(cx, Role::ListBoxOption, "Bay");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Bay"));
    desk.untouched();
    assert!(!desk.store.library_theme("nord").unwrap().modified);
}

#[gpui::test]
fn closing_names_every_theme_with_unsaved_work_and_keeps_it_on_a_change_of_mind(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    choose(&studio, cx, "nord");
    keys(cx, "ctrl-3");
    choose(&studio, cx, "gruvbox-dark");
    keys(cx, "ctrl-2 ctrl-q");
    let shown = tree(cx);
    shown.assert_visible(Role::AlertDialog, "Close without saving?");
    says(cx, "“Gruvbox Dark” and “Nord” have unsaved changes.");
    for key in ["tab", "tab", "shift-tab"] {
        keys(cx, key);
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert!(s.focused(&Key::Keep, w) || s.focused(&Key::Confirm, w));
        });
    }
    keys(cx, "ctrl-s ctrl-n escape");
    read(&studio, cx, |s| {
        assert!(s.question.is_none() && s.dirty());
        assert_eq!(s.kept.len(), 1);
    });
    keys(cx, "ctrl-q");
    click(cx, Role::Button, "Discard & close");
    assert!(cx.read(|cx| cx.windows().is_empty()));
    desk.untouched();
}

#[gpui::test]
fn the_list_narrows_by_name_and_tone_and_the_keyboard_walks_it(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    click(cx, Role::Tab, "Light themes");
    let rows = read(&studio, cx, crate::ui::sidebar::rows);
    assert!(rows.len() > 2 && rows.iter().all(|row| row.tone == Appearance::Light));
    keys(cx, "left");
    read(&studio, cx, |s| assert_eq!(s.library.tone, Some(Appearance::Dark)));
    click(cx, Role::Tab, "All themes");
    keys(cx, "ctrl-f");
    typed(cx, "nord");
    let shown = tree(cx);
    shown.assert_visible(Role::ListBoxOption, "Nord");
    assert!(shown.find(Role::ListBoxOption, "Gruvbox Dark").is_none());
    keys(cx, "down enter");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().id(), Some("nord")));
    keys(cx, "ctrl-f ctrl-a");
    typed(cx, "zzz");
    assert!(read(&studio, cx, crate::ui::sidebar::rows).is_empty());
    keys(cx, "escape");
    keys(cx, "down end");
    let last = read(&studio, cx, crate::ui::sidebar::rows).pop().unwrap();
    cx.update(|w, cx| assert!(studio.read(cx).focused(&Key::Row(last.id.clone()), w)));
    keys(cx, "home");
    read(&studio, cx, |s| {
        assert_eq!(s.library.cursor, Some(RowId::Theme("nullkeel-dark".into())));
    });
    keys(cx, "ctrl-f");
    typed(cx, "nord");
    keys(cx, "ctrl-n");
    assert_eq!(
        tree(cx).assert_visible(Role::ListBoxOption, "Untitled").selected,
        Some(true)
    );
    keys(cx, "ctrl-b");
    assert!(tree(cx).find(Role::ListBox, "Themes").is_none());
    keys(cx, "ctrl-b");
    tree(cx).assert_visible(Role::ListBox, "Themes");
}

#[gpui::test]
fn a_shipped_theme_is_edited_in_place_and_reset_to_the_original(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    click(cx, Role::Button, "Theme actions");
    assert!(tree(cx).find(Role::MenuItem, "Reset to original…").is_none());
    keys(cx, "escape");
    keys(cx, "ctrl-4");
    click(cx, Role::Button, "Save");
    says(cx, "Saved.");
    assert!(desk.store.library_theme("nord").unwrap().modified);
    let row = tree(cx).assert_visible(Role::ListBoxOption, "Nord").clone();
    assert!(row.value.unwrap().contains("Edited"));
    click(cx, Role::Button, "Theme actions");
    click(cx, Role::MenuItem, "Reset to original…");
    tree(cx).assert_visible(Role::AlertDialog, "Reset “Nord” to the original?");
    keys(cx, "enter");
    assert!(desk.store.library_theme("nord").unwrap().modified);
    click(cx, Role::Button, "Theme actions");
    click(cx, Role::MenuItem, "Reset to original…");
    click(cx, Role::Button, "Reset");
    says(cx, "“Nord” is back to the original.");
    assert!(!desk.store.library_theme("nord").unwrap().modified);
    read(&studio, cx, |s| {
        assert!(!s.dirty());
        assert_eq!(s.theme().unwrap().colors(), builtin::nord().colors);
    });
    desk.untouched();
}

#[gpui::test]
fn a_deleted_shipped_theme_waits_in_hidden_themes_until_it_is_restored(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    assert!(tree(cx).find(Role::Button, "Hidden themes (1)").is_none());
    choose(&studio, cx, "nord");
    let next = read(&studio, cx, |s| s.library.after("nord")).unwrap();
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Delete…");
    keys(cx, "enter");
    assert!(!desk.store.library_theme("nord").unwrap().hidden);
    press(&studio, cx, Key::More);
    keys(cx, "end enter tab enter");
    assert!(desk.store.library_theme("nord").unwrap().hidden);
    says(cx, "Deleted “Nord”.");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some(next.as_str()));
    });
    assert!(tree(cx).find(Role::ListBoxOption, "Nord").is_none());
    click(cx, Role::Button, "Hidden themes (1)");
    tree(cx).assert_visible(Role::ListBox, "Hidden themes");
    keys(cx, "escape");
    tree(cx).assert_visible(Role::ListBox, "Themes");
    click(cx, Role::Button, "Hidden themes (1)");
    click(cx, Role::ListBoxOption, "Restore Nord");
    says(cx, "Restored “Nord”.");
    assert!(!desk.store.library_theme("nord").unwrap().hidden);
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().id(), Some("nord")));
    assert!(tree(cx).find(Role::Button, "Hidden themes (1)").is_none());
    desk.untouched();
}

#[gpui::test]
fn deleting_the_applied_theme_moves_the_desktop_and_says_so(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    apply(&desk, "bay");
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Delete…");
    says(cx, "removed for good. The desktop changes to Nullkeel.");
    click(cx, Role::Button, "Delete");
    says(cx, "Deleted “Bay”. The desktop now shows Nullkeel Dark.");
    assert!(desk.store.library_theme("bay").is_none());
    assert_eq!(desk.store.display_appearance().unwrap().theme_id(), "nullkeel-dark");
}

#[gpui::test]
fn applying_saves_first_and_the_button_rests_once_the_desktop_shows_the_theme(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    click(cx, Role::Button, "Apply");
    assert_eq!(desk.store.display_appearance().unwrap().theme_id(), "nord");
    assert!(tree(cx).assert_visible(Role::Button, "Applied").disabled);
    let revision = desk.store.display_appearance().unwrap().revision();
    keys(cx, "ctrl-shift-a");
    assert_eq!(desk.store.display_appearance().unwrap().revision(), revision);
    keys(cx, "ctrl-2");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    tree(cx).assert_visible(Role::Button, "Apply");
    keys(cx, "ctrl-s");
    says(cx, "Apply to update the desktop.");
    assert_eq!(desk.store.display_appearance().unwrap().revision(), revision);
    tree(cx).assert_visible(Role::Button, "Apply");
    keys(cx, "ctrl-shift-a");
    let desktop = desk.store.display_appearance().unwrap();
    assert_eq!(*desktop.colors(), edited);
    tree(cx).assert_visible(Role::Button, "Applied");
}

#[gpui::test]
fn a_theme_the_desktop_refuses_stays_saved_and_says_why(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&desk.picture("dune.png", [20, 176, 200])));
    keys(cx, "ctrl-s");
    let before = desk.store.get_theme("bay").unwrap();
    std::fs::write(desk.store.user_themes_dir().join("bay/backgrounds/dune.png"), "text").unwrap();
    keys(cx, "ctrl-3 ctrl-shift-a");
    assert_ne!(desk.store.get_theme("bay").unwrap().colors, before.colors);
    says(cx, "Saved, but the desktop did not change.");
    read(&studio, cx, |s| assert!(s.error && !s.dirty()));
    keys(cx, "escape");
    read(&studio, cx, |s| assert!(!s.error));
}

#[gpui::test]
fn names_are_checked_before_saving_and_a_new_name_keeps_the_theme(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n ctrl-s");
    says(cx, "Name the theme first.");
    keys(cx, "escape");
    typed(cx, "nord");
    read(&studio, cx, |s| assert!(!s.error));
    keys(cx, "ctrl-s");
    says(cx, "Another theme has this name.");
    cx.update(|w, cx| assert!(studio.read(cx).name.read(cx).focus_handle(cx).is_focused(w)));
    typed(cx, "Harbor");
    keys(cx, "ctrl-s");
    assert!(desk.store.get_theme("harbor").is_some());
    keys(cx, "ctrl-a");
    typed(cx, "Port");
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("harbor").unwrap().name, "Port");
    assert!(desk.store.get_theme("port").is_none());
    keys(cx, "tab ctrl-z ctrl-z");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "nord"));
    desk.untouched();
}

#[gpui::test]
fn a_copy_and_a_counterpart_start_new_themes_and_leave_the_first_alone(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    keys(cx, "ctrl-3");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Create light counterpart");
    read(&studio, cx, |s| {
        let theme = s.theme().unwrap();
        assert_eq!(
            (theme.name.as_str(), theme.appearance),
            ("Nord Light", Appearance::Light)
        );
        assert!(theme.id().is_none());
    });
    choose(&studio, cx, "nord");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().colors(), edited));
    keys(cx, "ctrl-d");
    typed(cx, "Fjord");
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("fjord").unwrap().colors, edited);
    assert!(!desk.store.library_theme("nord").unwrap().modified);
    keys(cx, "ctrl-d");
    click(cx, Role::Button, "Discard");
    keys(cx, "enter");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Fjord copy"));
    click(cx, Role::Button, "Discard");
    keys(cx, "tab enter");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
    });
    desk.untouched();
}

#[gpui::test]
fn a_theme_changed_elsewhere_is_followed_or_kept_as_a_copy(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    let elsewhere = |name: &str| {
        let mut theme = open_theme(&desk.paths, "bay").unwrap();
        theme.name = name.into();
        save_theme(&desk.paths, &theme).unwrap()
    };
    elsewhere("Cove");
    keys(cx, "ctrl-r");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().name, "Cove");
        assert!(!s.dirty());
    });
    keys(cx, "ctrl-4");
    let latest = elsewhere("Dune");
    keys(cx, "ctrl-r");
    says(cx, "changed somewhere else");
    let shown = tree(cx);
    for gone in ["Save", "Apply"] {
        assert!(shown.find(Role::Button, gone).is_none());
    }
    keys(cx, "ctrl-s ctrl-shift-a");
    assert_eq!(open_theme(&desk.paths, "bay").unwrap().version(), latest.version());
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    click(cx, Role::Button, "Edit a copy");
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("cove-copy").unwrap().colors, edited);
    choose(&studio, cx, "bay");
    read(&studio, cx, |s| {
        assert!(s.superseded() && s.dirty());
    });
    keys(cx, "ctrl-z");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().map(|theme| theme.name.as_str()), Some("Dune"));
    });
    desk.untouched();
}

#[gpui::test]
fn a_failed_save_keeps_the_edits_and_the_reason_until_it_works(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let sea = desk.picture("sea.png", [20, 176, 200]);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-o");
    pick(cx, Some(&sea));
    typed(cx, "Foam");
    image::RgbImage::from_pixel(16, 9, image::Rgb([9, 9, 9]))
        .save(&sea)
        .unwrap();
    keys(cx, "ctrl-s");
    says(cx, "A picture changed.");
    read(&studio, cx, |s| assert!(s.dirty() && s.theme().unwrap().id().is_none()));
    assert!(desk.store.get_theme("foam").is_none());
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&sea));
    press(&studio, cx, Key::Picture(0));
    click(cx, Role::Button, "Remove");
    keys(cx, "ctrl-s");
    read(&studio, cx, |s| assert!(!s.dirty() && !s.error));
    assert_eq!(desk.store.get_theme("foam").unwrap().backgrounds.len(), 1);
}

#[gpui::test]
fn a_blank_theme_with_nothing_in_it_leaves_without_a_question(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    choose(&studio, cx, "nord");
    read(&studio, cx, |s| assert!(s.kept.is_empty()));
    keys(cx, "ctrl-n");
    resize(cx, 700., 700.);
    keys(cx, "ctrl-b");
    tree(cx).assert_visible(Role::ListBox, "Themes");
    keys(cx, "escape");
    assert!(tree(cx).find(Role::ListBox, "Themes").is_none());
    keys(cx, "ctrl-q");
    assert!(cx.read(|cx| cx.windows().is_empty()));
}

#[gpui::test]
fn what_is_typed_while_a_save_runs_is_kept_as_the_next_edit(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let picture = desk.picture("sea.png", [20, 90, 160]);
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, "Bay");
    keys(cx, "ctrl-shift-o");
    pick(cx, Some(&picture));
    let tile = read(&studio, cx, |s| s.session.as_ref().unwrap().tiles[0].clone());
    keys(cx, "ctrl-s");
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.name.update(cx, |field, cx| field.focus(w, cx));
        });
    });
    keys(cx, "end s ctrl-s x");
    assert_eq!(desk.store.get_theme("bay").unwrap().name, "Bays");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().name, "Baysx");
        assert!(s.dirty() && !s.superseded());
        assert!(std::sync::Arc::ptr_eq(&s.session.as_ref().unwrap().tiles[0], &tile));
    });
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("bay").unwrap().name, "Baysx");
}
