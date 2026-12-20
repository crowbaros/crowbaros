// SPDX-License-Identifier: MIT

use super::{Reply, Switcher, first_arrow_picture};
use crate::appearance::preview::{Operation, ThemeView};
use crate::{launcher, theme_catalog};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};

fn open(reply: Reply, cx: &mut TestAppContext) -> Switcher {
    let mut ui = Switcher::fixture(false, reply, cx);
    open_launcher(&mut ui, cx);
    ui
}

fn open_launcher(ui: &mut Switcher, cx: &mut TestAppContext) {
    cx.update(|cx| launcher::toggle(ui.model.clone(), cx));
    cx.run_until_parked();
    let handle = ui
        .model
        .read_with(cx, |m, _| m.popover::<launcher::Launcher>().unwrap());
    ui.window = VisualTestContext::from_window(*handle, cx);
    ui.window.update(|w, _| w.activate_window());
    ui.window.simulate_resize(size(px(960.), px(720.)));
    ui.window.run_until_parked();
}

fn search(ui: &mut Switcher, text: &str) {
    ui.window.simulate_input(text);
    ui.window.run_until_parked();
}

fn show_light(ui: &mut Switcher, cx: &mut TestAppContext) {
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["action"], "browse");
    let update = first_arrow_picture(ui, cx);
    cx.update(|cx| {
        assert!(crate::apply_appearance(&ui.model, update, cx));
        cx.refresh_windows();
    });
    ui.window.run_until_parked();
}

fn assert_reverted(ui: &Switcher, cx: &mut TestAppContext) {
    ui.assert_disconnected();
    assert_eq!(ui.trials().len(), 1);
    ui.model.read_with(cx, |m, _| {
        assert_eq!(m.trial_sequence, None);
        assert_eq!(m.themes.as_ref().unwrap().active.theme_id, "nullkeel-dark");
    });
    let late = first_arrow_picture(ui, cx);
    assert!(!cx.update(|cx| crate::apply_appearance(&ui.model, late, cx)));
}

#[gpui::test]
fn launcher_browses_themes_debounces_arrows_and_keeps_only_a_visible_receipt(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    let studio = crowbar_actions::apps::parse_desktop_entry(
        "com.crowbaros.ThemeStudio.desktop".into(),
        crate::launcher_client::THEME_STUDIO_DESKTOP.into(),
        "[Desktop Entry]\nType=Application\nName=Theme Studio\nExec=crowbaros-theme-studio\n",
        "C",
    )
    .unwrap();
    ui.model.update(cx, |m, _| m.apps.push(studio.into()));
    cx.update(|cx| launcher::refresh_entries(&ui.model, cx));
    search(&mut ui, "theme");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    for name in [
        "Themes →",
        "Switch to Dark",
        "Switch to Light",
        "Appearance",
        "Theme Studio",
    ] {
        assert!(tree.find(Role::ListBoxOption, name).is_some(), "{name}");
    }
    ui.keys("enter");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Button, "Back from Themes").is_some());
    assert!(tree.find(Role::ListBoxOption, "Switch to Dark").is_none());
    assert!(ui.trials().is_empty());
    ui.keys("down ctrl-n");
    ui.keys("enter");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Alert, "Loading preview…").is_some());
    ui.keys("enter");
    assert!(
        ui.model
            .read_with(cx, |m, _| m.popover::<launcher::Launcher>().is_some())
    );
    show_light(&mut ui, cx);
    ui.keys("enter");
    assert_eq!(ui.trials().len(), 2);
    assert_eq!(ui.trials()[1]["action"], "apply");
    assert_eq!(ui.trials()[1]["trial_id"], format!("{:032x}", 1));
    ui.assert_disconnected();
    ui.model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert_eq!(m.trial_sequence, Some(1));
        assert!(!m.cancellable_preview);
    });
}

#[gpui::test]
fn typing_never_starts_a_desktop_preview_until_a_theme_is_chosen(cx: &mut TestAppContext) {
    for (browse, query) in [
        (false, "nullkeel light"),
        (false, "switch to light"),
        (false, "nord"),
        (true, "light"),
        (true, "nord"),
    ] {
        let mut ui = open(Reply::Ready, cx);
        if browse {
            search(&mut ui, "themes");
            ui.keys("enter");
        }
        for character in query.chars() {
            search(&mut ui, &character.to_string());
            ui.window.executor().advance_clock(std::time::Duration::from_secs(1));
            ui.window.run_until_parked();
        }
        assert!(ui.trials().is_empty(), "{query}");
        let tree = crowbar_ui::assert_window_tree(&mut ui.window);
        assert!(tree.find(Role::Status, "Enter preview").is_some(), "{query}");
        ui.keys(if browse { "escape escape" } else { "escape" });
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()), "{query}");
    }

    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "themes");
    ui.keys("enter");
    search(&mut ui, "light");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    let scale = ui.window.update(|w, _| w.scale_factor());
    let at = tree
        .find(Role::ListBoxOption, "Nullkeel Light")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    ui.window.simulate_mouse_move(at, None, Default::default());
    ui.window.run_until_parked();
    ui.window
        .executor()
        .advance_clock(std::time::Duration::from_millis(100));
    ui.window.run_until_parked();
    show_light(&mut ui, cx);
    ui.keys("ctrl-a n o r d");
    assert_reverted(&ui, cx);
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Status, "Enter preview").is_some());
}

#[gpui::test]
fn arrowing_onto_a_theme_in_the_main_search_never_previews_it(cx: &mut TestAppContext) {
    for query in ["theme", "light", "nord"] {
        let mut ui = open(Reply::Ready, cx);
        search(&mut ui, query);
        for _ in 0..8 {
            ui.keys("down");
            ui.window.executor().advance_clock(std::time::Duration::from_secs(1));
            ui.window.run_until_parked();
        }
        assert!(ui.trials().is_empty(), "{query}");
        ui.keys("escape");
    }
}

#[gpui::test]
fn a_desktop_change_does_not_stop_tab_from_previewing_an_unpreviewed_row(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "nullkeel light");
    ui.model.update(cx, |m, _| {
        let catalog = m.themes.as_mut().unwrap();
        let mut extra = catalog.themes[0].clone();
        extra.id = "nullkeel-extra".into();
        catalog.themes.push(extra);
    });
    cx.update(gpui::App::refresh_windows);
    ui.window.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(
        tree.find(Role::Alert, "The desktop changed. Review the current choice.")
            .is_none()
    );
    ui.keys("tab");
    show_light(&mut ui, cx);
    ui.keys("escape escape");
    assert_reverted(&ui, cx);
}

#[gpui::test]
fn page_keys_preview_inside_themes(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "themes");
    ui.keys("enter");
    assert!(ui.trials().is_empty());
    ui.keys("pagedown");
    assert_eq!(ui.trials().len(), 1);
    assert_eq!(ui.trials()[0]["action"], "browse");
    ui.keys("escape escape");
    ui.assert_disconnected();
}

#[gpui::test]
fn launcher_tab_scopes_search_and_empty_backspace_releases_the_trial(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "palette");
    ui.keys("tab");
    ui.keys("ctrl-p");
    show_light(&mut ui, cx);
    ui.keys("backspace");
    assert_reverted(&ui, cx);
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::ListBoxOption, "Themes →").is_some());
    assert!(tree.find(Role::Button, "Back from Themes").is_none());
}

#[gpui::test]
fn pointer_highlight_previews_and_leaving_the_launcher_reverts(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "theme");
    ui.keys("enter");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    let scale = ui.window.update(|w, _| w.scale_factor());
    let at = tree
        .find(Role::ListBoxOption, "Nullkeel Light")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    ui.window.simulate_mouse_move(at, None, Default::default());
    ui.window.run_until_parked();
    ui.window
        .executor()
        .advance_clock(std::time::Duration::from_millis(100));
    ui.window.run_until_parked();
    show_light(&mut ui, cx);
    ui.window.deactivate_window();
    ui.window.run_until_parked();
    assert_reverted(&ui, cx);
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn launcher_filters_inside_themes_and_escape_reverts_without_saving(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "themes");
    ui.keys("enter");
    search(&mut ui, "light");
    ui.keys("enter");
    show_light(&mut ui, cx);
    ui.keys("escape");
    assert_reverted(&ui, cx);
    assert!(
        ui.model
            .read_with(cx, |m, _| m.popover::<launcher::Launcher>().is_some())
    );
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert_eq!(tree.find(Role::ListBoxOption, "Themes →").unwrap().selected, Some(true));
    assert!(tree.find(Role::Button, "Back from Themes").is_none());
    ui.keys("escape");
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn direct_launcher_preview_ends_on_a_command_focus_loss_toggle_or_switcher(cx: &mut TestAppContext) {
    for exit in ["command", "blur", "toggle", "switcher"] {
        let mut ui = open(Reply::Ready, cx);
        search(&mut ui, "nullkeel light");
        ui.keys("enter");
        show_light(&mut ui, cx);
        match exit {
            "command" => ui.keys("ctrl-a s n i p"),
            "blur" => ui.window.deactivate_window(),
            "toggle" => cx.update(|cx| launcher::toggle(ui.model.clone(), cx)),
            _ => cx.update(|cx| super::toggle(ui.model.clone(), cx)),
        }
        cx.run_until_parked();
        assert_eq!(ui.model.read_with(cx, |m, _| m.trial_sequence), None, "{exit}");
        assert_reverted(&ui, cx);
    }
}

#[gpui::test]
fn opening_the_launcher_releases_the_quick_themes_preview_before_browsing(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    show_light(&mut ui, cx);
    assert!(
        ui.model
            .read_with(cx, |m, _| m.cancellable_preview && m.trial_sequence == Some(1))
    );

    open_launcher(&mut ui, cx);
    assert_reverted(&ui, cx);
    search(&mut ui, "nord");
    ui.keys("enter");
    let requests = ui.trials();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["action"], "browse");
    assert_eq!(requests[1]["id"], "nord");
    ui.keys("escape");
    ui.assert_disconnected();
    assert_eq!(ui.trials(), requests);
}

#[gpui::test]
fn launcher_never_displaces_an_external_trial_or_keeps_a_receipt_after_reconnect(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    ui.model.update(cx, |m, _| m.trial_sequence = Some(71));
    search(&mut ui, "nord");
    ui.keys("enter");
    assert!(ui.trials().is_empty());
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(
        tree.find(Role::Alert, "Finish the other desktop preview, then try again.")
            .is_some()
    );
    ui.keys("escape");
    assert_eq!(ui.model.read_with(cx, |m, _| m.trial_sequence), Some(71));

    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "switch to light");
    ui.keys("enter");
    show_light(&mut ui, cx);
    cx.update(|cx| {
        cx.set_global(theme_catalog::Recovery::default());
        cx.refresh_windows();
    });
    cx.run_until_parked();
    ui.keys("enter escape");
    assert_reverted(&ui, cx);
}

#[gpui::test]
fn launcher_dismissal_cancels_both_the_debounce_and_an_unanswered_trial(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Withhold, cx);
    search(&mut ui, "nord");
    ui.window.simulate_keystrokes("enter");
    ui.window.run_until_parked();
    assert!(ui.window.update(|w, cx| {
        w.root::<launcher::Launcher>()
            .unwrap()
            .unwrap()
            .update(cx, |this, _| this.browser().pending.is_some())
    }));
    ui.keys("escape");
    assert!(ui.trials().is_empty());
    cx.update(|cx| launcher::toggle(ui.model.clone(), cx));
    cx.run_until_parked();
    search(&mut ui, "nullkeel light");
    ui.window.simulate_keystrokes("enter");
    ui.window.run_until_parked();
    let start = ui.window.update(|w, cx| {
        w.root::<launcher::Launcher>()
            .unwrap()
            .unwrap()
            .read(cx)
            .prepare_preview(cx)
            .unwrap()
    });
    let worker = std::thread::spawn(start);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while ui.owners.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < until);
        std::thread::yield_now();
    }
    ui.keys("escape");
    assert!(worker.join().unwrap().is_err());
    assert_reverted(&ui, cx);
}

#[gpui::test]
fn launcher_refusal_of_a_replacement_cannot_keep_the_previous_row(cx: &mut TestAppContext) {
    let mut ui = open(Reply::RefuseSecond, cx);
    search(&mut ui, "theme");
    ui.keys("enter ctrl-p");
    show_light(&mut ui, cx);
    ui.keys("up");
    ui.keys("tab down down enter");
    assert_eq!(ui.calls("favorite_theme")[0]["id"], "nord");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Status, "Enter preview").is_some());
    assert!(tree.find(Role::Status, "Enter keep").is_none());
    ui.keys("enter");
    ui.keys("escape");
    assert!(ui.trials().len() >= 2);
    assert!(ui.trials().iter().all(|command| command["action"] == "browse"));
    ui.assert_disconnected();
}

#[gpui::test]
fn launcher_returns_to_the_saved_design_without_applying_a_theme(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "theme");
    ui.keys("enter ctrl-p");
    show_light(&mut ui, cx);
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Status, "Enter keep").is_some());
    ui.keys("down");
    assert_reverted(&ui, cx);
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::Status, "Enter done").is_some());
    ui.keys("enter");
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    assert_eq!(ui.trials().len(), 1);

    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "switch to dark");
    ui.keys("enter");
    assert!(ui.trials().is_empty());
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn escape_during_a_launcher_handoff_closes_once_and_honors_the_service_reply(cx: &mut TestAppContext) {
    for (reply, customize, accepted) in [
        (Reply::Ready, false, true),
        (Reply::RefuseKeep, false, false),
        (Reply::Ready, true, true),
        (Reply::RefuseCustomize, true, false),
    ] {
        let mut ui = open(reply, cx);
        search(&mut ui, "theme");
        ui.keys("enter ctrl-p");
        show_light(&mut ui, cx);
        if customize {
            ui.keys("tab down");
        }
        ui.window.update(|w, cx| {
            let view = w.root::<launcher::Launcher>().unwrap().unwrap();
            w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            view.update(cx, |this, _| assert!(this.browser().busy));
            w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            assert!(ui.model.read(cx).active_popover.is_none());
            view.update(cx, |this, _| assert!(!this.browser().busy));
            assert_eq!(ui.model.read(cx).trial_sequence, Some(1));
        });
        ui.window.run_until_parked();
        ui.assert_disconnected();
        assert_eq!(ui.calls("customize_theme").len(), usize::from(customize));
        assert_eq!(ui.trials().len(), if customize { 1 } else { 2 });
        ui.model.read_with(cx, |m, _| {
            assert!(m.active_popover.is_none());
            assert_eq!(m.trial_sequence, accepted.then_some(1));
            assert!(!m.cancellable_preview);
            assert_eq!(
                m.themes.as_ref().unwrap().active.theme_id,
                if accepted { "nullkeel-light" } else { "nullkeel-dark" }
            );
        });
        ui.window.update(|w, cx| {
            w.root::<launcher::Launcher>().unwrap().unwrap().update(cx, |this, _| {
                assert!(this.browser().message.is_none());
            });
        });
    }
}

#[gpui::test]
fn theme_actions_use_the_selected_design_and_only_handoff_its_displayed_receipt(cx: &mut TestAppContext) {
    for (keys, op) in [
        ("enter", "theme_trial"),
        ("down enter", "customize_theme"),
        ("up enter", "launch"),
    ] {
        let mut ui = open(Reply::Ready, cx);
        search(&mut ui, "nullkeel light");
        ui.keys("tab");
        show_light(&mut ui, cx);
        let tree = crowbar_ui::assert_window_tree(&mut ui.window);
        for title in [
            "Apply theme",
            "Customize in Studio Settings",
            "Favorite",
            "Open in Theme Studio",
        ] {
            assert!(tree.find(Role::MenuItem, title).is_some(), "{title}");
        }
        ui.keys(keys);
        let calls = ui.calls(op);
        let last = calls.last().unwrap();
        match op {
            "theme_trial" => assert_eq!(last["command"]["trial_id"], format!("{:032x}", 1)),
            "customize_theme" => assert_eq!(last["trial_id"], format!("{:032x}", 1)),
            _ => assert_reverted(&ui, cx),
        }
        ui.assert_disconnected();
        assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
    }
}

#[gpui::test]
fn launcher_favorites_never_save_the_desktop(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "nullkeel light");
    ui.keys("tab");
    show_light(&mut ui, cx);
    ui.keys("down down enter");
    ui.keys("tab");
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::MenuItem, "Unfavorite").is_some());
    ui.keys("down down enter");
    assert_eq!(
        ui.calls("favorite_theme")
            .iter()
            .map(|c| c["favorite"].as_bool().unwrap())
            .collect::<Vec<_>>(),
        [true, false]
    );
    ui.keys("escape");
    assert_reverted(&ui, cx);
}

#[gpui::test]
fn launcher_refreshes_an_open_action_sheet_when_favorites_arrive(cx: &mut TestAppContext) {
    let mut ui = open(Reply::Ready, cx);
    search(&mut ui, "nord");
    ui.window.update(|w, cx| {
        w.root::<launcher::Launcher>().unwrap().unwrap().update(cx, |this, _| {
            let browser = this.browser();
            browser.install(crowbar_protocol::launcher::ThemeGuide {
                revision: browser.revision,
                choices: Vec::new(),
            });
        });
    });
    ui.keys("tab down down");
    ui.window.update(|w, cx| {
        w.root::<launcher::Launcher>().unwrap().unwrap().update(cx, |this, cx| {
            this.browser().load_guide(w, cx);
        });
    });
    ui.window.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut ui.window);
    assert!(tree.find(Role::MenuItem, "Unfavorite").is_some());
    ui.keys("enter");
    assert_eq!(ui.calls("favorite_theme")[0]["favorite"], false);
    ui.keys("escape");
}

#[gpui::test]
fn launcher_does_not_send_a_queued_keep_or_handoff_to_a_reconnected_service(cx: &mut TestAppContext) {
    for customize in [false, true] {
        let mut ui = open(Reply::Ready, cx);
        search(&mut ui, "nullkeel light");
        ui.keys("enter");
        show_light(&mut ui, cx);
        ui.window.update(|w, cx| {
            w.root::<launcher::Launcher>().unwrap().unwrap().update(cx, |this, cx| {
                let browser = this.browser();
                let owner = browser.displayed(cx).unwrap().owner.clone();
                let action = if customize {
                    Operation::Customize(Some(owner))
                } else {
                    Operation::Keep(owner)
                };
                browser.operate(action, w, cx);
                cx.set_global(theme_catalog::Recovery::default());
            });
        });
        ui.window.run_until_parked();
        ui.keys("escape");
        assert_reverted(&ui, cx);
        assert!(ui.calls("customize_theme").is_empty());
    }
}
