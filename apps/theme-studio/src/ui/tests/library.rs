// SPDX-License-Identifier: MIT

use super::{Desk, Key, choose, click, keys, pick, press, read, resize, says, tree, typed};
use crate::ui::{Action, Root, Studio, library::RowId};
use crowbar_actions::appearance::{
    self, AppearanceChange,
    library::{WorkingTheme, delete_theme, open_theme, save_theme},
};
use crowbar_theme::{Appearance, builtin};
use gpui::{AppContext, Focusable, Role, TestAppContext};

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
        assert_eq!(theme.accent_sample().rgb(), 0x2998d1);
        assert_eq!(theme.pictures().len(), 1);
    });
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Theme("missing".into())));
    says(
        cx,
        "The theme “missing” is no longer here. Showing Nullkeel Dark instead.",
    );
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
    });
    let (studio, cx) = desk.launch(cx, Some(crate::Open::Picture("/nowhere/sea.png".into())));
    says(cx, "“sea.png” did not open.");
    says(cx, "Showing Nullkeel Dark instead.");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
    });
    let version = open_theme(&desk.paths, "nord").unwrap().version().unwrap();
    delete_theme(&desk.paths, "nord", &version).unwrap();
    let (_, cx) = desk.launch(cx, Some(crate::Open::Theme("nord".into())));
    says(
        cx,
        "“Nord” is in Hidden themes, where you can restore it. Showing Nullkeel Dark instead.",
    );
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
    says(cx, "removed for good. The desktop changes to Nullkeel Dark.");
    click(cx, Role::Button, "Delete");
    says(cx, "Deleted “Bay”. The desktop now shows Nullkeel Dark.");
    assert!(desk.store.library_theme("bay").is_none());
    assert_eq!(desk.store.display_appearance().unwrap().theme_id(), "nullkeel-dark");
}

#[gpui::test]
fn deleting_nullkeel_from_the_desktop_moves_it_to_a_theme_the_library_marks(cx: &mut TestAppContext) {
    let desk = Desk::new();
    apply(&desk, "nullkeel-light");
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Delete…");
    says(cx, "The desktop changes to Nullkeel Paper.");
    click(cx, Role::Button, "Delete");
    says(cx, "Deleted “Nullkeel Light”. The desktop now shows Nullkeel Paper.");
    let row = tree(cx).assert_visible(Role::ListBoxOption, "Nullkeel Paper").clone();
    assert!(row.value.unwrap().contains("On the desktop"));
    assert_eq!(row.selected, Some(true));
    tree(cx).assert_visible(Role::Button, "Applied");
}

#[gpui::test]
fn a_deletion_that_leaves_an_app_behind_says_so_in_full(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    apply(&desk, "bay");
    let styles = desk.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    std::fs::remove_file(&styles).ok();
    std::fs::create_dir_all(&styles).unwrap();
    let (studio, cx) = desk.open(cx);
    press(&studio, cx, Key::More);
    click(cx, Role::MenuItem, "Delete…");
    click(cx, Role::Button, "Delete");
    says(
        cx,
        "Deleted “Bay”. The desktop now shows Nullkeel Dark. Appearance saved",
    );
    read(&studio, cx, |s| assert!(s.error));
    tree(cx).assert_visible(Role::Button, "Dismiss");
}

#[gpui::test]
fn a_theme_with_an_unreadable_wallpaper_can_be_deleted_or_reset(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let sea = desk.picture("sea.png", [20, 176, 200]);
    desk.save("Bay", std::slice::from_ref(&sea));
    let mut nord = open_theme(&desk.paths, "nord").unwrap();
    nord.picture(&desk.paths, &sea, crowbar_actions::appearance::library::PictureUse::Add)
        .unwrap();
    save_theme(&desk.paths, &nord).unwrap();
    for id in ["bay", "nord"] {
        let file = desk.store.user_themes_dir().join(id).join("backgrounds/sea.png");
        std::fs::write(file, "text").unwrap();
    }
    let (studio, cx) = desk.open(cx);
    click(cx, Role::ListBoxOption, "Nord");
    says(cx, "The wallpaper sea.png cannot be read.");
    let shown = tree(cx);
    assert_eq!(shown.assert_visible(Role::ListBoxOption, "Nord").selected, Some(true));
    shown.assert_visible(Role::Heading, "“Nord” cannot be opened");
    click(cx, Role::Button, "Theme actions");
    click(cx, Role::MenuItem, "Reset to original…");
    click(cx, Role::Button, "Reset");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().id(), Some("nord")));
    click(cx, Role::ListBoxOption, "Bay");
    assert!(tree(cx).find(Role::Button, "Reset to original…").is_none());
    click(cx, Role::Button, "Delete…");
    click(cx, Role::Button, "Delete");
    says(cx, "Deleted “Bay”.");
    assert!(desk.store.library_theme("bay").is_none());
    read(&studio, cx, |s| assert!(s.session.is_some() && s.broken.is_none()));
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
            (theme.name.as_str(), theme.appearance()),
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
        assert!(!s.superseded() && !s.dirty());
        assert_eq!(s.theme().map(|theme| theme.name.as_str()), Some("Dune"));
    });
    desk.untouched();
}

fn renamed(desk: &Desk, id: &str, name: &str) {
    let mut theme = open_theme(&desk.paths, id).unwrap();
    theme.name = name.into();
    save_theme(&desk.paths, &theme).unwrap();
}

fn deleted(desk: &Desk, id: &str) {
    let version = open_theme(&desk.paths, id).unwrap().version().unwrap();
    delete_theme(&desk.paths, id, &version).unwrap();
}

#[gpui::test]
fn undone_edits_of_a_theme_changed_elsewhere_wait_until_they_are_given_up_or_copied(cx: &mut TestAppContext) {
    let desk = Desk::new();
    for name in ["Bay", "Cove"] {
        desk.save(name, &[]);
    }
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    keys(cx, "ctrl-4");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    renamed(&desk, "bay", "Dune");
    keys(cx, "ctrl-r");
    cx.update(|w, cx| studio.update(cx, |s, cx| s.focus_on(Key::EditCopy, w, cx)));
    keys(cx, "ctrl-z");
    says(cx, "changed somewhere else");
    keys(cx, "ctrl-shift-z");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().colors(), edited));
    keys(cx, "ctrl-z");
    choose(&studio, cx, "cove");
    choose(&studio, cx, "bay");
    click(cx, Role::Button, "Edit a copy");
    keys(cx, "tab ctrl-shift-z");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().colors(), edited);
        assert_eq!(s.theme().unwrap().id(), None);
    });
    choose(&studio, cx, "bay");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Dune"));
}

#[gpui::test]
fn a_restored_theme_opens_with_the_edits_that_waited_for_it(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    keys(cx, "ctrl-4");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    deleted(&desk, "nord");
    keys(cx, "ctrl-r");
    says(cx, "was deleted somewhere else");
    click(cx, Role::Button, "Hidden themes (1)");
    click(cx, Role::ListBoxOption, "Restore Nord");
    read(&studio, cx, |s| {
        assert!(s.kept.is_empty() && s.dirty() && !s.superseded());
        assert_eq!(s.theme().unwrap().colors(), edited);
    });
    keys(cx, "ctrl-q");
    says(cx, "“Nord” has unsaved changes.");
}

#[gpui::test]
fn a_new_theme_takes_the_name_of_a_deleted_one_whose_edits_become_a_copy(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    keys(cx, "ctrl-4");
    let edited = read(&studio, cx, |s| s.theme().unwrap().colors());
    deleted(&desk, "bay");
    keys(cx, "ctrl-n ctrl-r");
    typed(cx, "Bay");
    keys(cx, "ctrl-s");
    says(cx, "Saved.");
    keys(cx, "ctrl-3 ctrl-q");
    says(cx, "“Bay” and “Bay copy” have unsaved changes.");
    keys(cx, "escape");
    click(cx, Role::ListBoxOption, "Bay copy");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().colors(), edited));
    keys(cx, "ctrl-s");
    assert_eq!(desk.store.get_theme("bay-copy").unwrap().colors, edited);
}

#[gpui::test]
fn the_keyboard_keeps_working_when_the_focused_control_disappears(cx: &mut TestAppContext) {
    let desk = Desk::new();
    for name in ["Bay", "Cove"] {
        desk.save(name, &[]);
    }
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    let held = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = studio.read(cx);
            assert!(s.focus.contains_focused(w, cx));
        });
        let before = read(&studio, cx, |s| s.wants_sidebar);
        keys(cx, "ctrl-b");
        assert_ne!(read(&studio, cx, |s| s.wants_sidebar), before);
        keys(cx, "ctrl-b");
    };
    let focus = |cx: &mut gpui::VisualTestContext, key: Key| {
        cx.update(|w, cx| studio.update(cx, |s, cx| s.focus_on(key, w, cx)));
        cx.run_until_parked();
    };
    let reload = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| studio.update(cx, crate::ui::Studio::reload));
    };
    focus(cx, Key::Row(RowId::Theme("cove".into())));
    deleted(&desk, "cove");
    reload(cx);
    held(cx);
    keys(cx, "ctrl-4");
    focus(cx, Key::More);
    renamed(&desk, "bay", "Dune");
    reload(cx);
    held(cx);
    focus(cx, Key::Latest);
    keys(cx, "enter tab enter");
    held(cx);
}

#[gpui::test]
fn opening_a_theme_that_changed_since_the_list_was_read_settles_on_the_latest(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    renamed(&desk, "bay", "Cove");
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(crate::ui::Action::Choose(RowId::Theme("bay".into())), w, cx);
        });
    });
    let steps = std::iter::from_fn(|| cx.executor().tick().then_some(()))
        .take(1000)
        .count();
    assert!(steps < 100, "{steps}");
    tree(cx).assert_visible(Role::ListBoxOption, "Cove");
    keys(cx, "ctrl-4");
    read(&studio, cx, |s| assert!(s.dirty() && !s.superseded()));
    keys(cx, "ctrl-s");
    says(cx, "Saved.");
    for name in ["Dune", "Cove", "Dune"] {
        renamed(&desk, "bay", name);
        keys(cx, "ctrl-r");
        read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, name));
    }
    desk.untouched();
}

#[gpui::test]
fn edits_of_a_theme_changed_or_deleted_elsewhere_can_be_given_up(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    keys(cx, "ctrl-4");
    renamed(&desk, "bay", "Dune");
    keys(cx, "ctrl-r");
    click(cx, Role::Button, "Discard edits");
    keys(cx, "enter");
    read(&studio, cx, |s| assert!(s.dirty() && s.superseded()));
    click(cx, Role::Button, "Discard edits");
    click(cx, Role::Button, "Discard");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().name, "Dune");
        assert!(!s.dirty() && s.kept.is_empty());
    });
    keys(cx, "ctrl-4");
    deleted(&desk, "bay");
    keys(cx, "ctrl-r");
    says(cx, "was deleted somewhere else");
    choose(&studio, cx, "nord");
    click(cx, Role::ListBoxOption, "Dune");
    click(cx, Role::Button, "Edit a copy");
    keys(cx, "ctrl-s");
    assert!(desk.store.get_theme("dune-copy").is_some());
    assert!(tree(cx).find(Role::ListBoxOption, "Dune").is_none());
    keys(cx, "ctrl-3");
    deleted(&desk, "dune-copy");
    keys(cx, "ctrl-r");
    click(cx, Role::Button, "Discard edits");
    click(cx, Role::Button, "Discard");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
    });
    keys(cx, "ctrl-q");
    assert!(cx.read(|cx| cx.windows().is_empty()));
}

#[gpui::test]
fn an_open_theme_deleted_elsewhere_gives_way_to_the_one_on_the_desktop(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let saved = desk.save("Bay", &[]);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "bay");
    delete_theme(&desk.paths, "bay", &saved.version().unwrap()).unwrap();
    keys(cx, "ctrl-r");
    says(cx, "“Bay” was deleted somewhere else. Showing Nullkeel Dark instead.");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-dark"));
    });
}

#[gpui::test]
fn a_load_overtaken_by_a_new_theme_does_not_stop_the_window_from_following_the_library(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(crate::ui::Action::Choose(RowId::Theme("nord".into())), w, cx);
            s.execute(crate::ui::Action::Blank, w, cx);
        });
    });
    cx.run_until_parked();
    typed(cx, "Bay");
    keys(cx, "ctrl-s");
    renamed(&desk, "bay", "Cove");
    keys(cx, "ctrl-r");
    read(&studio, cx, |s| {
        assert_eq!(s.theme().unwrap().name, "Cove");
        assert!(!s.superseded());
    });
}

#[gpui::test]
fn a_folder_that_cannot_be_written_is_named_and_the_focus_stays(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let desk = Desk::new();
    let themes = desk.store.user_themes_dir();
    std::fs::create_dir_all(&themes).unwrap();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    keys(cx, "ctrl-3");
    std::fs::set_permissions(&themes, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::create_dir(themes.join("probe")).is_ok() {
        return;
    }
    press(&studio, cx, Key::Save);
    std::fs::set_permissions(&themes, std::fs::Permissions::from_mode(0o700)).unwrap();
    says(cx, "Could not save “Nord”. Theme Studio cannot write to");
    says(cx, "config/themes. Make the folder writable, then try again.");
    assert!(tree(cx).assert_visible(Role::Button, "Save").focused);
    keys(cx, "enter");
    says(cx, "Saved.");
}

#[gpui::test]
fn a_long_name_shows_its_start_and_turns_into_a_field_in_place(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let long = "The Long Winter Evening Theme Of The Northern Harbor Master Edition";
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    typed(cx, long);
    keys(cx, "tab");
    let shown = tree(cx);
    let name = shown.assert_visible(Role::TextInput, "Theme name");
    assert!(!name.focused && name.value.as_deref() == Some(long));
    keys(cx, "shift-tab");
    assert!(tree(cx).assert_visible(Role::TextInput, "Theme name").focused);
    keys(cx, "tab");
    click(cx, Role::TextInput, "Theme name");
    typed(cx, "Harbor");
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Harbor"));
}

#[gpui::test]
fn a_saved_theme_stays_in_view_when_its_row_moves(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (_, cx) = desk.open(cx);
    resize(cx, 1000., 420.);
    keys(cx, "ctrl-n");
    typed(cx, "Zephyr");
    keys(cx, "ctrl-s");
    let row = tree(cx).assert_visible(Role::ListBoxOption, "Zephyr").clone();
    assert_eq!(row.selected, Some(true));
}

#[gpui::test]
fn a_small_window_still_says_what_happened(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "nord");
    for width in [500., 360., 213.] {
        resize(cx, width, 640.);
        keys(cx, "ctrl-3");
        keys(cx, "ctrl-s");
        says(cx, "Saved.");
        keys(cx, "ctrl-4 ctrl-s");
    }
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

#[gpui::test]
fn a_theme_finishes_opening_while_a_file_chooser_is_open(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.save("Bay", &[]);
    cx.update(crate::ui::init);
    let mut studio = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Studio::new(desk.paths.clone(), None, w, cx));
        view.update(cx, |s, cx| s.execute(Action::FromImage, w, cx));
        studio = Some(view.clone());
        Root::new(view, w, cx)
    });
    let studio = studio.unwrap();
    super::resize(cx, 1180., 780.);
    super::pick(cx, None);
    read(&studio, cx, |s| assert!(s.ready()));
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.execute(Action::Choose(RowId::Theme("bay".into())), w, cx);
            s.execute(Action::FromImage, w, cx);
        });
    });
    cx.run_until_parked();
    super::pick(cx, None);
    keys(cx, "ctrl-4");
    read(&studio, cx, |s| {
        assert!(s.ready() && s.dirty());
        assert_eq!(s.theme().and_then(WorkingTheme::id), Some("bay"));
    });
}
