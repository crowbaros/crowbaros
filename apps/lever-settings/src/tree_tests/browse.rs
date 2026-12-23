use super::{assert_window_tree, click, focus_name, open, tab_to};
use crate::view::LeverSettingsView;
use gpui::{Entity, PathPromptOptions, Role, TestAppContext, VisualTestContext};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

const FORMS: [(&str, &str, &str, bool); 6] = [
    ("project-limits", "Browse for a folder", "Project folder", true),
    ("project-capabilities", "Browse for a folder", "Image folder path", true),
    ("harnesses", "Browse for the program", "Program path", false),
    ("harnesses", "Browse for a config folder", "Config folder", true),
    ("add-step-3", "Browse for the program", "Program path", false),
    ("add-step-3", "Browse for a config folder", "Config folder", true),
];

fn form<'a>(scene: &str, cx: &'a mut TestAppContext) -> (Entity<LeverSettingsView>, &'a mut VisualTestContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open(scene, cx);
    match scene {
        "project-limits" => click(window, Role::Button, "Manage"),
        "project-capabilities" => {
            click(window, Role::ComboBox, "Folder");
            click(window, Role::ListBoxOption, "Another folder…");
        }
        _ => {}
    }
    (view, window)
}

fn text(window: &mut VisualTestContext, field: &str) -> String {
    let tree = assert_window_tree(window);
    let input = tree
        .find(Role::TextInput, field)
        .unwrap_or_else(|| panic!("no {field}"));
    input.value.clone().unwrap_or_default()
}

fn says(window: &mut VisualTestContext, words: &str) -> bool {
    assert_window_tree(window)
        .controls
        .iter()
        .any(|control| control.role == Role::Status && !control.hidden && control.name.contains(words))
}

fn answer(window: &mut VisualTestContext, choose: impl FnOnce(&PathPromptOptions) -> Option<Vec<PathBuf>>) {
    window.simulate_path_prompt_response(choose);
    window.run_until_parked();
}

#[gpui::test]
fn every_path_field_can_be_filled_by_browsing_from_the_keyboard(cx: &mut TestAppContext) {
    for (scene, button, field, folder) in FORMS {
        let (_, window) = form(scene, cx);
        tab_to(window, button);
        window.simulate_keystrokes("enter enter space");
        assert!(window.did_prompt_for_paths(), "{scene} {button}");
        assert!(says(window, "A chooser is already open."), "{scene} {button}");
        answer(window, |options| {
            assert_eq!(
                (options.directories, options.files),
                (folder, !folder),
                "{scene} {button}"
            );
            assert!(!options.multiple);
            Some(vec!["/opt/.tools/chosen here".into()])
        });
        assert!(!window.did_prompt_for_paths(), "{scene} {button} asked twice");
        assert!(!says(window, "chooser"), "{scene} {button}");
        assert_eq!(text(window, field), "/opt/.tools/chosen here", "{scene}");
        assert_eq!(focus_name(window), field, "{scene}");
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn canceling_or_losing_the_chooser_keeps_what_was_typed_and_returns_to_the_field(cx: &mut TestAppContext) {
    for (scene, button, field, _) in FORMS {
        let (_, window) = form(scene, cx);
        click(window, Role::TextInput, field);
        window.simulate_keystrokes("ctrl-a");
        window.simulate_input("/typed/by hand");
        click(window, Role::Button, button);
        answer(window, |_| None);
        assert_eq!(text(window, field), "/typed/by hand", "{scene}");
        assert_eq!(focus_name(window), field, "{scene}");
        assert!(!says(window, "chooser"), "{scene}");
        click(window, Role::Button, button);
        answer(window, |_| Some(vec!["not/a/full/path".into()]));
        assert_eq!(text(window, field), "/typed/by hand", "{scene}");
        assert!(says(window, "Could not use the chooser"), "{scene}");
        assert_eq!(focus_name(window), field, "{scene}");
        window.simulate_input("!");
        assert_eq!(text(window, field), "/typed/by hand!", "{scene}");
        assert!(!says(window, "chooser"), "{scene}");
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_path_the_field_cannot_hold_is_explained_and_changes_nothing(cx: &mut TestAppContext) {
    let (_, window) = form("harnesses", cx);
    let before = text(window, "Config folder");
    for (path, reason) in [
        (
            OsString::from_vec(b"/work/\xff".to_vec()),
            "characters Lever cannot use",
        ),
        ("/work/two\nlines".into(), "characters Lever cannot use"),
        (format!("/{}", "work/".repeat(200)).into(), "too long"),
    ] {
        click(window, Role::Button, "Browse for a config folder");
        answer(window, |_| Some(vec![path.into()]));
        assert!(says(window, reason), "{reason}");
        assert_eq!(text(window, "Config folder"), before);
        assert!(assert_window_tree(window).find(Role::Button, "Discard").is_none());
    }
}

#[gpui::test]
fn a_late_choice_cannot_reach_another_harness_or_a_form_opened_since(cx: &mut TestAppContext) {
    let late = |window: &mut VisualTestContext| answer(window, |_| Some(vec!["/late/choice".into()]));
    let (view, window) = form("harnesses", cx);
    click(window, Role::Button, "Browse for a config folder");
    let next = assert_window_tree(window)
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
        .unwrap()
        .name
        .clone();
    click(window, Role::ListItem, &next);
    click(window, Role::Button, "Browse for a config folder");
    assert!(!says(window, "chooser"));
    late(window);
    assert_ne!(text(window, "Config folder"), "/late/choice");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode-work"));
        assert!(!v.state.draft_is_dirty());
    });
    answer(window, |_| Some(vec!["/work/config".into()]));
    assert_eq!(text(window, "Config folder"), "/work/config");
    window.update(|w, _| w.remove_window());

    let (_, window) = form("project-limits", cx);
    click(window, Role::Button, "Browse for a folder");
    window.simulate_keystrokes("escape");
    click(window, Role::Button, "Manage");
    late(window);
    assert_eq!(text(window, "Project folder"), "");
    window.update(|w, _| w.remove_window());

    let (view, window) = form("add-step-3", cx);
    click(window, Role::Button, "Browse for the program");
    window.simulate_keystrokes("escape");
    late(window);
    view.read_with(window, |v, cx| {
        assert!(v.state.add_wizard.is_none());
        assert_ne!(v.wiz_program_input.read(cx).text(), "/late/choice");
    });
}

#[gpui::test]
fn a_chosen_program_waits_for_save_like_a_typed_one(cx: &mut TestAppContext) {
    let (view, window) = form("harnesses", cx);
    click(window, Role::Button, "Browse for the program");
    answer(window, |_| Some(vec!["/opt/tools/opencode".into()]));
    let program = |window: &mut VisualTestContext| {
        view.read_with(window, |v, _| {
            v.state.selected_instance().unwrap().config.program.clone()
        })
    };
    assert_ne!(program(window), "/opt/tools/opencode");
    click(window, Role::Button, "Save");
    assert_eq!(program(window), "/opt/tools/opencode");
}

#[gpui::test]
fn a_second_field_says_a_chooser_is_open_until_it_is_answered(cx: &mut TestAppContext) {
    let (_, window) = form("harnesses", cx);
    let program = text(window, "Program path");
    click(window, Role::Button, "Browse for a config folder");
    click(window, Role::Button, "Browse for the program");
    assert!(says(window, "A chooser is already open."));
    answer(window, |_| Some(vec!["/work/config".into()]));
    assert!(!window.did_prompt_for_paths());
    assert!(!says(window, "chooser"));
    assert_eq!(text(window, "Config folder"), "/work/config");
    assert_eq!(text(window, "Program path"), program);
}

#[gpui::test]
fn a_choice_survives_lever_restarting_behind_the_chooser(cx: &mut TestAppContext) {
    for (scene, button, field, _) in FORMS
        .into_iter()
        .filter(|(scene, ..)| matches!(*scene, "project-limits" | "harnesses"))
    {
        let (view, window) = form(scene, cx);
        click(window, Role::Button, button);
        view.update(window, |v, cx| {
            v.state.apply_disconnected("Lever stopped.".into());
            cx.notify();
        });
        window.run_until_parked();
        view.update(window, |v, cx| {
            v.state.connected = true;
            cx.notify();
        });
        window.run_until_parked();
        answer(window, |_| Some(vec!["/work/chosen".into()]));
        assert_eq!(text(window, field), "/work/chosen", "{scene} {button}");
        assert_eq!(focus_name(window), field, "{scene} {button}");
        window.update(|w, _| w.remove_window());
    }
}
