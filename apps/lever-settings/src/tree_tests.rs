// SPDX-License-Identifier: MIT
mod browse;
pub(super) mod paired_home;

use crate::gallery::{GalleryBackend, state_for_scene};
use crate::view::LeverSettingsView;
use crowbar_protocol::lever::{AgentHomeReply, AgentHomeRequest};
use crowbar_ui::assert_window_tree;
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use std::sync::Arc;

pub(super) fn open<'a>(
    scene: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<LeverSettingsView>, &'a mut VisualTestContext) {
    open_with_events(scene, None, cx)
}

fn open_with_events<'a>(
    scene: &str,
    events: Option<async_channel::Receiver<crate::backend::LiveEvent>>,
    cx: &'a mut TestAppContext,
) -> (Entity<LeverSettingsView>, &'a mut VisualTestContext) {
    let state = state_for_scene(scene).unwrap_or_else(|error| panic!("scene {scene} failed: {error}"));
    let (backend, providers) = GalleryBackend::for_scene(scene);
    cx.update(|cx| {
        if !cx.has_global::<gpui_component::Theme>() {
            gpui_component::init(cx);
        }
    });
    let (view, window) = cx.add_window_view(|w, cx| {
        let view = LeverSettingsView::new(state, providers, Arc::new(backend), events, None, w, cx);
        crate::gallery_view(view, w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    window.run_until_parked();
    (view, window)
}

#[gpui::test]
fn page_focus_and_selection_follow_the_keyboard_and_the_named_tabs(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("general", cx);
    tab_to(window, "Providers");
    let general = assert_window_tree(window);
    general.assert_visible(Role::TabList, "Settings pages");
    for name in [
        "Harnesses",
        "Threads",
        "Projects",
        "General",
        "Providers",
        "Capabilities",
    ] {
        let page = general.assert_visible(Role::Tab, name);
        assert_eq!(page.focused, name == "Providers");
        assert_eq!(page.selected, Some(name == "General"));
        assert!(!page.disabled);
    }
    window.simulate_keystrokes("enter");
    let providers = assert_window_tree(window);
    assert_eq!(providers.assert_visible(Role::Tab, "Providers").selected, Some(true));
    providers.assert_visible(Role::Tab, "Harnesses").click(window);
    let harnesses = assert_window_tree(window);
    harnesses.assert_visible(Role::TabList, "Harness settings");
    harnesses.assert_visible(Role::Button, "Add harness");
    for selected in ["Setup", "Models", "Environment"] {
        assert_window_tree(window)
            .assert_visible(Role::Tab, selected)
            .click(window);
        let detail = assert_window_tree(window);
        for name in ["Setup", "Models", "Environment"] {
            assert_eq!(detail.assert_visible(Role::Tab, name).selected, Some(name == selected));
        }
    }
}

#[gpui::test]
fn settings_headings_name_the_page_before_its_sections(cx: &mut TestAppContext) {
    for (scene, headings) in [
        ("harnesses", &["Harnesses"][..]),
        ("add-step-3", &["Add harness"][..]),
        (
            "threads",
            &[
                "Threads",
                "New threads",
                "Titles",
                "Delegation",
                "Resource limits per project",
            ][..],
        ),
        (
            "general",
            &["General", "Window and drawer", "Project copies", "Lever"][..],
        ),
    ] {
        let (_, window) = open(scene, cx);
        let tree = assert_window_tree(window);
        let labels: Vec<_> = tree
            .controls
            .iter()
            .filter(|c| c.role == Role::Heading)
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(labels, headings);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn provider_and_capability_gallery_scenes_expose_accessible_controls(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::{builtin::builtin_themes, contrast_ratio};
    for theme in builtin_themes().into_iter().take(2) {
        let palette = crowbar_ui::UiPalette::from_theme(&theme);
        for ink in [palette.text, palette.muted] {
            assert!(contrast_ratio(palette.surface, ink) >= 4.5);
        }
        for (scene, role, control) in [
            ("providers-empty", Role::Status, "No Providers configured"),
            ("providers-configured", Role::Button, "OpenAI Images · Set in keyring"),
            ("providers-locked", Role::Button, "OpenAI Images · Locked"),
            ("providers-http", Role::Switch, "Allow plain HTTP"),
            ("providers-unsaved", Role::Button, "Discard"),
            (
                "capabilities-ambiguous",
                Role::Status,
                "More than one target is ready. Choose a Harness or a Provider and Model.",
            ),
            (
                "capabilities-automatic",
                Role::Status,
                "Image generation uses OpenAI Images · gpt-image-1.",
            ),
            ("capabilities-harness", Role::RadioButton, "Harness · Antigravity"),
            (
                "capabilities-provider",
                Role::RadioButton,
                "Provider · OpenAI Images / gpt-image-1",
            ),
            ("capabilities-off", Role::RadioButton, "Off"),
        ] {
            let (view, window) = open(scene, cx);
            window.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.palette = palette;
                    v.sync_input_palettes(cx);
                    cx.notify();
                });
            });
            let tree = assert_window_tree(window);
            let target = tree.find(role, control).unwrap_or_else(|| panic!("{scene} {control}"));
            assert!(!target.disabled, "{scene}");
            if role == Role::RadioButton {
                assert_eq!(target.selected, Some(true));
            }
            if scene.starts_with("providers-") && scene != "providers-empty" {
                let scale = f64::from(window.update(|w, _| w.scale_factor()));
                for label in ["Provider name", "Base URL", "Model ID", "Provider API key"] {
                    if label == "Provider API key" && scene == "providers-locked" {
                        continue;
                    }
                    let role = if label == "Provider API key" {
                        Role::PasswordInput
                    } else {
                        Role::TextInput
                    };
                    let bounds = tree.find(role, label).unwrap().bounds.unwrap();
                    assert!(bounds.x1 - bounds.x0 >= 240. * scale, "{scene} {label} {bounds:?}");
                }
            }
            if scene == "providers-locked" {
                assert!(tree.find(Role::PasswordInput, "Provider API key").is_none());
                for label in ["Clear API key", "Remove Provider"] {
                    assert!(tree.find(Role::Button, label).unwrap().disabled);
                }
            }
            let width = 800. * f64::from(window.update(|w, _| w.scale_factor()));
            for c in &tree.controls {
                if let Some(b) = c.bounds
                    && !c.hidden
                {
                    assert!(b.x0 >= 0. && b.x1 <= width, "{scene} {} {b:?}", c.name);
                }
            }
            window.update(|w, _| w.remove_window());
        }
    }
}

pub(super) fn tab_to(window: &mut VisualTestContext, label: &str) {
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        if focus_name(window) == label {
            return;
        }
    }
    panic!("Tab did not reach {label}");
}

#[gpui::test]
fn provider_keyboard_add_replace_clear_and_remove(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ProviderKeyStatus;
    cx.update(crate::bind_settings_keys);
    for add in ["Add OpenAI Images", "Add Google Gemini"] {
        let (view, window) = open("providers-empty", cx);
        tab_to(window, add);
        window.simulate_keystrokes("enter");
        assert_eq!(focus_name(window), "Provider name");
        tab_to(window, "Provider API key");
        window.simulate_keystrokes("shift-tab");
        assert_eq!(focus_name(window), "Model ID");
        window.simulate_keystrokes("tab");
        for input in ["sample", "replacement"] {
            window.simulate_input(input);
            let tree = assert_window_tree(window);
            assert!(
                tree.find(Role::PasswordInput, "Provider API key")
                    .unwrap()
                    .value
                    .is_none()
            );
            assert!(
                tree.controls
                    .iter()
                    .all(|c| !c.name.contains(input) && !c.value.as_deref().is_some_and(|v| v.contains(input)))
            );
            tab_to(window, "Save Provider");
            window.simulate_keystrokes("space");
            assert_eq!(focus_name(window), "Provider name");
            view.read_with(window, |v, cx| {
                assert_eq!(
                    v.providers.selected_status().unwrap().key_status,
                    ProviderKeyStatus::Set
                );
                assert!(!v.providers.draft_is_dirty());
                assert!(v.provider_secret_input.read(cx).is_empty());
            });
            tab_to(window, "Provider API key");
        }
        tab_to(window, "Clear API key");
        window.simulate_keystrokes("enter");
        assert_eq!(focus_name(window), "Save Provider");
        window.simulate_keystrokes("enter");
        view.read_with(window, |v, _| {
            assert_eq!(
                v.providers.selected_status().unwrap().key_status,
                ProviderKeyStatus::NotSet
            );
        });
        tab_to(window, "Remove Provider");
        window.simulate_keystrokes("enter");
        assert_eq!(focus_name(window), "Cancel");
        window.simulate_keystrokes("tab space");
        assert_eq!(focus_name(window), "Add OpenAI Images");
        assert!(
            assert_window_tree(window)
                .find(Role::Status, "No Providers configured")
                .is_some()
        );
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn provider_changes_and_close_ask_before_dropping_a_masked_draft(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-configured", cx);
    tab_to(window, "Provider API key");
    window.simulate_input("sample");
    let entered = assert_window_tree(window);
    let key = entered.assert_visible(Role::PasswordInput, "Provider API key");
    assert!(key.focused && key.value.is_none());
    crowbar_ui::assert_window_omits(window, "sample");
    window.simulate_keystrokes("ctrl-q");
    let confirmation = assert_window_tree(window);
    confirmation.assert_visible(Role::AlertDialog, "You have unsaved Provider edits.");
    assert!(!confirmation.assert_visible(Role::Button, "Discard & close").disabled);
    assert!(confirmation.assert_visible(Role::Button, "Keep editing").focused);
    crowbar_ui::assert_window_omits(window, "sample");
    assert_eq!(focus_name(window), "Keep editing");
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "Provider API key");
    click(window, Role::Button, "Add Google Gemini");
    assert_eq!(focus_name(window), "Keep editing");
    window.simulate_keystrokes("escape");
    view.read_with(window, |v, cx| assert!(!v.provider_secret_input.read(cx).is_empty()));
    click(window, Role::Tab, "Capabilities");
    assert_window_tree(window).assert_visible(Role::AlertDialog, "Discard Provider edits and open Capabilities?");
    assert_eq!(focus_name(window), "Keep editing");
    window.simulate_keystrokes("tab enter");
    assert_eq!(focus_name(window), "Capabilities");
    crowbar_ui::assert_window_omits(window, "sample");
    view.read_with(window, |v, cx| {
        assert!(v.provider_secret_input.read(cx).is_empty());
        assert!(!v.providers.draft_is_dirty());
    });
}

#[gpui::test]
fn provider_watch_preserves_edits_and_clears_the_key_when_locked(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let state = state_for_scene("providers-configured").unwrap();
    let (backend, providers) = GalleryBackend::for_scene("providers-configured");
    let mut snapshot = providers.status.clone();
    let (tx, rx) = async_channel::unbounded();
    let (view, window) =
        cx.add_window_view(|w, cx| LeverSettingsView::new(state, providers, Arc::new(backend), Some(rx), None, w, cx));
    let send = |status| {
        tx.try_send(crate::backend::LiveEvent::Providers(Box::new(status)))
            .unwrap();
    };
    snapshot.image_generation.providers[0].name = "Shared".into();
    send(snapshot.clone());
    window.run_until_parked();
    view.read_with(window, |v, cx| {
        assert_eq!(v.provider_name_input.read(cx).text(), "Shared");
    });
    tab_to(window, "Provider name");
    window.simulate_input(" draft");
    tab_to(window, "Provider API key");
    window.simulate_input("sample");
    snapshot.image_generation.providers[1].name = "Remote".into();
    send(snapshot.clone());
    window.run_until_parked();
    view.read_with(window, |v, cx| assert!(!v.provider_secret_input.read(cx).is_empty()));
    snapshot.image_generation.providers[0].key_status = crowbar_protocol::lever::ProviderKeyStatus::Locked;
    send(snapshot);
    window.run_until_parked();
    assert_window_tree(window).assert_visible(Role::Status, "Unlock the keyring to edit this key.");
    crowbar_ui::assert_window_omits(window, "sample");
    view.read_with(window, |v, cx| {
        assert!(v.provider_secret_input.read(cx).is_empty());
        assert!(v.provider_name_input.read(cx).text().contains("draft"));
        assert!(v.providers.draft_is_dirty());
    });
}

#[gpui::test]
fn provider_http_warning_requires_consent_only_off_loopback(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-configured", cx);
    for (url, warning) in [
        ("http://localhost:8080", false),
        ("http://[::1]", false),
        ("https://images.example.org", false),
        ("http://images.example.org", true),
    ] {
        window.update(|_, cx| {
            view.read(cx)
                .provider_base_url_input
                .clone()
                .update(cx, |i, cx| i.set_text(url, cx));
        });
        let tree = assert_window_tree(window);
        assert_eq!(tree.find(Role::Switch, "Allow plain HTTP").is_some(), warning);
        assert_eq!(tree.find(Role::Button, "Save Provider").unwrap().disabled, warning);
    }
    tab_to(window, "Allow plain HTTP");
    window.simulate_keystrokes("space");
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    view.read_with(window, |v, _| {
        let saved = v.providers.selected_status().unwrap();
        assert!(saved.allow_insecure_http);
        assert_eq!(saved.key_status, crowbar_protocol::lever::ProviderKeyStatus::NotSet);
    });
}

#[gpui::test]
fn provider_keys_do_not_follow_an_address_edit_and_auth_is_optional_only_on_custom_servers(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ProviderKeyStatus;
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-empty", cx);
    tab_to(window, "Add OpenAI Images");
    window.simulate_keystrokes("enter");
    assert!(
        assert_window_tree(window)
            .find(Role::Switch, "Require an API key")
            .is_none()
    );
    tab_to(window, "Provider API key");
    window.simulate_input("sample");
    window.update(|_, cx| {
        view.read(cx)
            .provider_base_url_input
            .clone()
            .update(cx, |i, cx| i.set_text("http://localhost:9876", cx));
    });
    view.read_with(window, |v, cx| {
        assert!(v.provider_secret_input.read(cx).is_empty());
        assert!(!v.providers.secret_pending);
    });
    tab_to(window, "Require an API key");
    window.simulate_keystrokes("space");
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    tab_to(window, "Provider API key");
    window.simulate_input(" invalid");
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    view.read_with(window, |v, cx| {
        assert!(v.state.refusal_error.is_some());
        assert!(v.provider_secret_input.read(cx).is_empty());
        assert_eq!(
            v.providers.selected_status().unwrap().key_status,
            ProviderKeyStatus::NotRequired
        );
    });
    for expected in [
        ProviderKeyStatus::NotRequired,
        ProviderKeyStatus::NotSet,
        ProviderKeyStatus::NotRequired,
    ] {
        view.read_with(window, |v, _| {
            assert_eq!(v.providers.selected_status().unwrap().key_status, expected);
        });
        tab_to(window, "Require an API key");
        window.simulate_keystrokes("space");
        tab_to(window, "Save Provider");
        window.simulate_keystrokes("enter");
    }
}

#[gpui::test]
fn provider_capability_choices_switch_by_keyboard(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("capabilities-ambiguous", cx);
    for label in [
        "Harness · Antigravity",
        "Provider · OpenAI Images / gpt-image-1",
        "Off",
        "Automatic",
    ] {
        tab_to(window, label);
        window.simulate_keystrokes("space");
        assert_eq!(focus_name(window), label);
        let tree = assert_window_tree(window);
        assert_eq!(tree.find(Role::RadioButton, label).unwrap().selected, Some(true));
        assert_eq!(
            tree.controls
                .iter()
                .filter(|c| c.role == Role::RadioButton && c.selected == Some(true))
                .count(),
            1
        );
    }
}

#[gpui::test]
fn removing_a_pinned_provider_switches_image_generation_off(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("capabilities-provider", cx);
    click(window, Role::Tab, "Providers");
    tab_to(window, "Remove Provider");
    window.simulate_keystrokes("enter tab enter");
    click(window, Role::Tab, "Capabilities");
    let tree = assert_window_tree(window);
    assert_eq!(tree.find(Role::RadioButton, "Off").unwrap().selected, Some(true));
    assert!(
        tree.find(Role::RadioButton, "Provider · OpenAI Images / gpt-image-1")
            .is_none()
    );
    assert!(tree.find(Role::Status, "Image generation is off.").is_some());
}

#[gpui::test]
fn provider_drafts_survive_external_changes_without_overwriting_them(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-unsaved", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut changed = v.providers.status.clone();
            changed.image_generation.providers[0].name = "Changed elsewhere".into();
            v.apply_provider_update(changed, cx);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, "Save Provider").unwrap().disabled);
    assert!(tree.find(Role::Button, "Clear API key").unwrap().disabled);
    view.read_with(window, |v, cx| {
        assert_eq!(v.provider_name_input.read(cx).text(), "OpenAI Images (draft)");
    });
    tab_to(window, "Discard");
    window.simulate_keystrokes("enter tab space");
    assert_eq!(focus_name(window), "Provider name");
    view.read_with(window, |v, cx| {
        assert_eq!(v.provider_name_input.read(cx).text(), "Changed elsewhere");
    });
}

#[gpui::test]
fn setup_actions_are_available_at_the_minimum_size(cx: &mut TestAppContext) {
    for (scene, action, step) in [
        ("add-step-1", "Continue", "Step 1 of 3 · Harness"),
        ("add-step-2", "Continue", "Step 2 of 3 · Name and colour"),
        ("add-step-3", "Add harness", "Step 3 of 3 · Runtime"),
    ] {
        let (_view, window) = open(scene, cx);
        let tree = assert_window_tree(window);
        let wizard = tree.assert_visible(Role::Group, "Add harness");
        assert_eq!(
            wizard.value.as_deref(),
            Some(match scene {
                "add-step-1" => "Choose a harness. Use a separate settings folder for each account.",
                "add-step-2" => "Give this Claude Code instance a name you’ll recognise in the Model picker.",
                _ => "Lever checks the program after you add Claude Work.",
            })
        );
        tree.assert_visible(Role::Button, "Close Add harness");
        let scale = f64::from(window.update(|window, _| window.scale_factor()));
        assert!(!tree.find(Role::Status, step).unwrap().hidden);
        let heading = tree.find(Role::Heading, "Add harness").unwrap().bounds.unwrap();
        let first = match scene {
            "add-step-1" => tree.find(Role::RadioButton, "OpenCode"),
            "add-step-2" => tree.find(Role::TextInput, "Name"),
            _ => tree.find(Role::TextInput, "Program path"),
        }
        .unwrap()
        .bounds
        .unwrap();
        let height = tree.find(Role::Button, action).unwrap().bounds.unwrap().height();
        let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
        assert!(
            (heading.x0 - first.x0).abs() <= 2. * scale && (cancel.x0 - first.x0).abs() <= 2. * scale,
            "{scene} {first:?}"
        );
        for name in ["Cancel", action] {
            let button = tree.find(Role::Button, name).unwrap();
            assert!(!button.hidden && !button.disabled, "{scene} {name}");
            let b = button.bounds.unwrap();
            assert_eq!(b.height(), height);
            assert!(
                b.x0 >= 0. && b.x1 <= 800. * scale && b.y0 >= 0. && b.y1 <= 640. * scale && b.y1 - b.y0 >= 26. * scale,
                "{scene} {name} {b:?}"
            );
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn connecting_to_lever_announces_progress_before_the_harnesses_arrive(cx: &mut TestAppContext) {
    let (_, window) = open("connecting", cx);
    let tree = assert_window_tree(window);
    let status = tree.find(Role::Status, "Connecting to Lever…").unwrap();
    assert!(!status.hidden && status.bounds.is_some());
    assert!(tree.find(Role::Button, "Check harnesses").unwrap().disabled);
    assert!(tree.find(Role::Button, "Add harness").unwrap().disabled);
}

#[gpui::test]
fn offline_settings_announce_unavailable_actions_and_keep_navigation(cx: &mut TestAppContext) {
    let (view, window) = open("stopped", cx);
    let tree = assert_window_tree(window);
    assert!(tree.controls.iter().any(|c| c.role == Role::Status
        && c.name.contains("Monitor")
        && c.name.contains("Services & Storage")
        && c.name.contains("crowbar-lever")));
    assert!(tree.find(Role::Status, "Reconnecting…").is_some());
    assert!(tree.find(Role::Button, "Check harnesses").unwrap().disabled);
    let add = tree.find(Role::Button, "Add harness").unwrap();
    assert!(add.disabled);
    let scale = window.update(|window, _| window.scale_factor());
    window.simulate_click(add.center_logical(scale).unwrap(), gpui::Modifiers::none());
    window.run_until_parked();
    view.read_with(window, |view, _| assert!(view.state.add_wizard.is_none()));
    let general = tree.find(Role::Tab, "General").unwrap();
    assert!(!general.disabled);
    window.simulate_click(general.center_logical(scale).unwrap(), gpui::Modifiers::none());
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert_eq!(tree.find(Role::Tab, "General").unwrap().selected, Some(true));
    assert!(
        tree.find(Role::ComboBox, "Keep copies after integration")
            .unwrap()
            .disabled
    );
    assert!(tree.find(Role::Button, "Refresh").unwrap().disabled);
    assert!(tree.find(Role::Status, "Reconnecting…").is_some());
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.state.apply_disconnected("Could not start Lever watcher.".into());
            cx.notify();
        });
    });
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Status, "Reconnecting…").is_none());
    assert!(tree.find(Role::Status, "Could not start Lever watcher.").is_some());
}

#[gpui::test]
fn cancelling_setup_with_the_keyboard_discards_the_masked_field(cx: &mut TestAppContext) {
    for action in ["add-wizard-cancel", "add-wizard-close"] {
        let (view, window) = open("add-step-3", cx);
        window.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.wiz_new_env_sensitive = true;
                v.wiz_new_env_secret_input
                    .update(cx, |i, cx| i.set_text("example value", cx));
                w.focus(&v.focus_for(action, cx), cx);
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        crowbar_ui::assert_window_omits(window, "example value");
        assert!(
            tree.controls.iter().all(|c| !c.name.contains("example value")
                && !c.value.as_deref().is_some_and(|x| x.contains("example value")))
        );
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        view.read_with(window, |v, cx| {
            assert!(v.state.add_wizard.is_none());
            assert!(v.wiz_new_env_secret_input.read(cx).text().is_empty());
            assert!(!v.wiz_new_env_sensitive);
        });
        window.update(|w, _| w.remove_window());
    }
}

pub(super) fn click(window: &mut VisualTestContext, role: Role, label: &str) {
    let tree = assert_window_tree(window);
    let control = tree.find(role, label).unwrap_or_else(|| panic!("missing {label}"));
    assert!(!control.hidden && !control.disabled, "{label}");
    let scale = window.update(|w, _| w.scale_factor());
    window.simulate_click(
        control
            .center_logical(scale)
            .unwrap_or_else(|| panic!("missing bounds for {label}")),
        gpui::Modifiers::none(),
    );
    window.run_until_parked();
}

#[gpui::test]
fn editing_an_instance_keeps_save_visible_and_asks_before_switching(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    let tree = assert_window_tree(window);
    let width = 800. * f64::from(window.update(|w, _| w.scale_factor()));
    for field in ["Display name", "Program path", "Config folder", "Launch arguments"] {
        let input = tree.find(Role::TextInput, field).unwrap();
        let b = input.bounds.unwrap_or_else(|| panic!("{field} {input:?}"));
        assert!(b.x1 <= width && b.x0 >= 0., "{field} {b:?}");
    }
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.name_input.update(cx, |i, cx| i.set_text("Draft name", cx));
        });
    });
    window.run_until_parked();
    click(window, Role::Tab, "Models");
    let tree = assert_window_tree(window);
    assert_eq!(tree.find(Role::Tab, "Models").unwrap().selected, Some(true));
    assert!(!tree.find(Role::Button, "Save").unwrap().hidden);
    assert!(tree.find(Role::Switch, "Show Model openai/gpt-5").is_some());
    let next = tree
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
        .unwrap()
        .name
        .clone();
    click(window, Role::ListItem, &next);
    click(window, Role::Button, "Keep editing");
    view.read_with(window, |v, cx| {
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode"));
        assert_eq!(v.name_input.read(cx).text(), "Draft name");
    });
    click(window, Role::ListItem, &next);
    click(window, Role::Button, "Discard & switch");
    view.read_with(window, |v, cx| {
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode-work"));
        assert_eq!(v.name_input.read(cx).text(), "Work");
    });
}

#[gpui::test]
fn the_desktop_install_walkthrough_lands_on_the_instance_and_both_install_buttons(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("harnesses", cx);
    window.simulate_resize(size(px(980.), px(720.)));
    window.run_until_parked();
    let targets: std::collections::BTreeMap<String, [f32; 2]> =
        serde_json::from_str(include_str!("../tests/install-clicks.json")).unwrap();
    for name in ["claude-code", "install"] {
        let [x, y] = targets[name];
        window.simulate_click(gpui::point(px(x), px(y)), gpui::Modifiers::none());
        window.run_until_parked();
        view.read_with(window, |v, _| {
            assert_eq!(v.state.selected_id.as_deref(), Some("claude-code"));
        });
    }
    assert_eq!(focus_name(window), "Cancel");
    let tree = assert_window_tree(window);
    let accept = tree.find(Role::Button, "Install").unwrap();
    assert!(!accept.hidden && !accept.disabled);
    let bounds = accept.bounds.unwrap();
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let [x, y] = targets["confirm"].map(|coordinate| f64::from(coordinate) * scale);
    assert!(
        bounds.x0 < x && x < bounds.x1 && bounds.y0 < y && y < bounds.y1,
        "{bounds:?} ({x}, {y})"
    );
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "Install");
    view.read_with(window, |v, _| {
        assert!(v.state.confirm.is_none() && v.state.install.running().is_none());
    });
}

#[gpui::test]
fn install_shows_one_decision_next_to_the_source_and_cancels_back_to_the_trigger(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("install-confirm", cx);
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::AlertDialog, "Install and switch on Claude Code?");
    assert!(tree.assert_visible(Role::Button, "Cancel").focused);
    assert!(!tree.assert_visible(Role::Button, "Install").disabled);
    let actions: Vec<_> = tree
        .controls
        .iter()
        .filter(|c| c.role == Role::Button && c.name == "Install")
        .collect();
    assert_eq!(actions.len(), 1);
    let source = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("https://downloads.claude.ai/"))
        .unwrap();
    let tabs = tree.find(Role::Tab, "Setup").unwrap().bounds.unwrap();
    let install = actions[0].bounds.unwrap();
    assert!(source.bounds.unwrap().y1 <= install.y0 && install.y1 <= tabs.y0);
    assert_eq!(focus_name(window), "Cancel");
    window.simulate_keystrokes("escape");
    click(window, Role::Button, "Install");
    assert_eq!(focus_name(window), "Cancel");
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Install");
    view.read_with(window, |v, _| {
        assert!(v.state.confirm.is_none() && v.state.install.running().is_none());
    });
}

#[gpui::test]
fn an_install_decision_or_failure_leaves_room_for_the_runtime_fields(cx: &mut TestAppContext) {
    for scene in ["install-confirm", "install-failed"] {
        let (_, window) = open(scene, cx);
        if scene == "install-failed" {
            window.simulate_resize(size(px(980.), px(720.)));
            window.run_until_parked();
        }
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let field = tree.find(Role::TextInput, "Launch arguments").unwrap().bounds.unwrap();
        assert!(field.height() / scale >= 37., "{scene} {field:?}");
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn retrying_a_failed_install_asks_again_and_keeps_the_download_reason_with_the_instance(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("install-failed", cx);
    let tree = assert_window_tree(window);
    let reason = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("HTTP status 503"))
        .unwrap();
    let (summary, source) = reason.name.split_once('\n').unwrap();
    assert!(summary.contains("HTTP status 503") && source.starts_with("https://downloads.claude.ai/"));
    assert!(reason.bounds.unwrap().y1 <= tree.find(Role::Tab, "Setup").unwrap().bounds.unwrap().y0);
    let other = tree
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
        .unwrap();
    let failed = tree
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.name.starts_with("Claude Code,"))
        .unwrap();
    click(window, Role::ListItem, &other.name);
    let elsewhere = assert_window_tree(window);
    assert!(elsewhere.find(Role::Button, "Retry install").is_none());
    assert!(elsewhere.controls.iter().any(|c| c.role == Role::Status
        && c.name.contains("Claude Code was not installed.")
        && c.name.contains("HTTP status 503")));
    click(window, Role::ListItem, &failed.name);
    click(window, Role::Button, "Retry install");
    assert_eq!(focus_name(window), "Cancel");
    view.read_with(window, |v, _| {
        assert!(v.state.install.running().is_none() && v.state.install.failure().is_none());
    });
}

#[gpui::test]
fn sensitive_variable_actions_identify_each_name_without_its_value(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("sensitive-set", cx);
    window.simulate_resize(size(px(1040.), px(980.)));
    click(window, Role::Tab, "Environment");
    for action in ["Replace", "Set"] {
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                let mut snapshot = v.state.snapshot().clone();
                let target = snapshot
                    .instances
                    .iter_mut()
                    .find(|i| i.config.id == "opencode-work")
                    .unwrap();
                target.sensitive_env_set = if action == "Replace" {
                    target.config.sensitive_env.clone()
                } else {
                    Vec::new()
                };
                v.state.apply_snapshot(snapshot);
                cx.notify();
            });
        });
        for key in ["OPENAI_API_KEY", "ANTHROPIC_API_KEY"] {
            let name = format!("{action} {key}");
            let tree = assert_window_tree(window);
            assert!(tree.find(Role::Button, action).is_none());
            tree.assert_visible(Role::Button, &name).click(window);
            let editing = assert_window_tree(window);
            assert!(editing.assert_visible(Role::PasswordInput, "New secret value").focused);
            window.simulate_input("example-entry");
            crowbar_ui::assert_window_omits(window, "example-entry");
            let cancel = format!("Cancel editing {key}");
            assert_window_tree(window)
                .assert_visible(Role::Button, &cancel)
                .click(window);
            assert_eq!(focus_name(window), name);
            view.read_with(window, |v, cx| assert!(v.edit_secret_input.read(cx).is_empty()));
        }
    }
}

#[gpui::test]
fn the_locked_keyring_keeps_variable_names_and_disables_removal(cx: &mut TestAppContext) {
    let (_, window) = open("sensitive-locked", cx);
    click(window, Role::Tab, "Environment");
    let tree = assert_window_tree(window);
    let remove = tree
        .find(Role::Button, "Remove sensitive variable OPENAI_API_KEY")
        .unwrap();
    assert!(remove.disabled && !remove.hidden);
    assert!(
        tree.controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("Unlock the desktop"))
    );
    assert!(tree.find(Role::Button, "Account sign-in").is_some());
    for action in ["Replace OPENAI_API_KEY", "Set OPENAI_API_KEY"] {
        assert!(tree.find(Role::Button, action).is_none());
    }
    assert!(tree.find(Role::PasswordInput, "New secret value").is_none());
}

#[gpui::test]
fn saving_a_swatch_keeps_the_notice_and_an_unsaved_name_until_the_next_edit(cx: &mut TestAppContext) {
    let (view, window) = open("unsaved", cx);
    click(window, Role::Button, "Choose accent colour");
    click(window, Role::RadioButton, "Accent colour Mint");
    let status = "Saved accent colour.";
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Status, status).is_some());
    assert!(tree.find(Role::Button, "Reset OpenCode to defaults").is_some());
    assert!(tree.find(Role::Status, "Unsaved fields").is_some());
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let saved = &v.state.selected_instance().unwrap().config;
            assert_eq!(saved.name, "OpenCode");
            assert_eq!(saved.accent, "#5EC287");
            assert_eq!(v.name_input.read(cx).text(), "OpenCode Personal");
            v.name_input.update(cx, |i, cx| i.set_text("OpenCode Home", cx));
        });
    });
    window.run_until_parked();
    assert!(assert_window_tree(window).find(Role::Status, status).is_none());
}

#[gpui::test]
fn the_colour_picker_stays_on_the_name_row_and_fits_the_editor(cx: &mut TestAppContext) {
    let (_, window) = open("harnesses", cx);
    let tree = assert_window_tree(window);
    let name = tree.find(Role::TextInput, "Display name").unwrap().bounds.unwrap();
    let accent = tree.find(Role::Button, "Choose accent colour").unwrap().bounds.unwrap();
    assert!(accent.y0 >= name.y0 && accent.y1 <= name.y1 && accent.x1 < name.x0);
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    assert!(accent.width() >= 44. * scale && name.width() >= 300. * scale);
    click(window, Role::Button, "Choose accent colour");
    let tree = assert_window_tree(window);
    let hex = tree.find(Role::TextInput, "Accent colour").unwrap().bounds.unwrap();
    assert!(hex.x1 <= name.x1 + 2. && hex.x1 - hex.x0 >= 88. * f64::from(window.update(|w, _| w.scale_factor())));
    assert_eq!(
        tree.controls
            .iter()
            .filter(|c| c.role == Role::RadioButton && !c.hidden)
            .count(),
        crate::state::ACCENT_SWATCHES.len()
    );
}

#[gpui::test]
fn the_switch_target_extends_beyond_the_track_without_selecting_the_harness(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    let tree = assert_window_tree(window);
    let toggle = tree.find(Role::Switch, "Enable Work").unwrap();
    let scale = window.update(|window, _| window.scale_factor());
    let bounds = toggle.bounds.unwrap();
    assert!(bounds.height() >= 24. * f64::from(scale), "{bounds:?}");
    let mut point = toggle.center_logical(scale).unwrap();
    point.y -= px(11.);
    window.simulate_click(point, gpui::Modifiers::none());
    window.run_until_parked();
    view.read_with(window, |v, _| {
        assert!(!v.state.instance("opencode-work").unwrap().config.enabled);
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode"));
    });
}

#[gpui::test]
fn the_harness_list_leaves_room_around_the_first_row_for_keyboard_focus(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("many-models", cx);
    let tree = assert_window_tree(window);
    let row = tree
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.selected == Some(true))
        .unwrap();
    for _ in 0..12 {
        window.simulate_keystrokes("tab");
        if focus_name(window) == row.name {
            break;
        }
    }
    assert_eq!(focus_name(window), row.name);
    let tree = assert_window_tree(window);
    let list = tree.find(Role::List, "Harnesses").unwrap().bounds.unwrap();
    let item = tree.find(Role::ListItem, &row.name).unwrap().bounds.unwrap();
    let gap = 4. * f64::from(window.update(|w, _| w.scale_factor()));
    assert!(
        item.x0 >= list.x0 + gap && item.x1 <= list.x1 - gap && item.y0 >= list.y0 + gap && item.y1 <= list.y1 - gap,
        "{item:?} in {list:?}"
    );
}

#[gpui::test]
fn instance_switches_align_with_status_below_short_and_long_names(cx: &mut TestAppContext) {
    for scene in ["harnesses", "many-models"] {
        let (_, window) = open(scene, cx);
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let rows = tree.controls.iter().filter(|c| c.role == Role::ListItem);
        assert_eq!(rows.clone().count(), 3);
        for row in rows {
            let name = row.name.split(',').next().unwrap();
            let switch = tree
                .find(Role::Switch, &format!("Enable {name}"))
                .unwrap()
                .bounds
                .unwrap();
            let bounds = row.bounds.unwrap();
            assert!(
                (7. ..=11.).contains(&((bounds.y1 - switch.y1) / scale)) && switch.y0 >= bounds.y0 + 28. * scale,
                "{name} {bounds:?} {switch:?}"
            );
            assert!(switch.x1 < bounds.x1);
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn models_can_be_reordered_and_shown_without_changing_the_chosen_harness(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    window.simulate_resize(size(px(800.), px(760.)));
    window.run_until_parked();
    click(window, Role::Tab, "Models");
    let tree = assert_window_tree(window);
    let first_up = tree
        .find(Role::Button, "Move Model anthropic/claude-sonnet-4 up")
        .unwrap();
    assert!(first_up.disabled);
    let next_up = tree.find(Role::Button, "Move Model openai/gpt-5 up").unwrap();
    assert!(!next_up.disabled);
    assert_eq!(first_up.bounds.unwrap().x0, next_up.bounds.unwrap().x0);
    assert_eq!(
        next_up.bounds.unwrap().x0,
        tree.find(Role::Button, "Move Model local/qwen-coder up")
            .unwrap()
            .bounds
            .unwrap()
            .x0
    );
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let remove = tree
        .find(Role::Button, "Remove added Model local/qwen-coder")
        .unwrap()
        .bounds
        .unwrap();
    let up = tree
        .find(Role::Button, "Move Model local/qwen-coder up")
        .unwrap()
        .bounds
        .unwrap();
    let down = tree
        .find(Role::Button, "Move Model local/qwen-coder down")
        .unwrap()
        .bounds
        .unwrap();
    assert!(up.x0 - remove.x1 >= 12. * scale && down.x0 - up.x1 <= 4. * scale);
    assert!(
        [remove, up, down]
            .iter()
            .all(|b| b.width() >= 24. * scale && b.height() >= 24. * scale)
    );
    click(window, Role::Button, "Move Model openai/gpt-5 up");
    assert_eq!(focus_name(window), "Move Model openai/gpt-5 down");
    click(window, Role::Button, "Move Model openai/gpt-4o-mini down");
    assert_eq!(focus_name(window), "Move Model openai/gpt-4o-mini up");
    click(window, Role::Switch, "Show Model openai/gpt-4o-mini");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode"));
        let rows = v.state.resolved_models_for("opencode");
        assert_eq!(rows[0].id, "openai/gpt-5");
        assert!(rows.iter().all(|row| !row.hidden));
    });
    click(window, Role::Button, "Remove added Model local/qwen-coder");
    assert_eq!(focus_name(window), "Add Model");
}

#[gpui::test]
fn disable_all_hides_the_listed_models_and_enable_all_brings_them_back(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("harnesses", cx);
    click(window, Role::Tab, "Models");
    let (disable, enable) = ("Disable all listed Models", "Enable all listed Models");
    let tree = assert_window_tree(window);
    let toggle = tree.find(Role::Button, disable).unwrap().bounds.unwrap();
    let preferences = tree
        .find(Role::Button, "Suggestions and compaction")
        .unwrap()
        .bounds
        .unwrap();
    let add = tree.find(Role::Button, "Add Model").unwrap().bounds.unwrap();
    assert!(
        preferences.x1 <= toggle.x0 && toggle.x1 <= add.x1,
        "{preferences:?} {toggle:?} {add:?}"
    );
    assert!(
        toggle.y0 >= preferences.y0 && toggle.y1 <= preferences.y1,
        "{preferences:?} {toggle:?}"
    );
    let rows = |window: &mut VisualTestContext| {
        view.read_with(window, |v, _| {
            v.state
                .resolved_models_for("opencode")
                .into_iter()
                .map(|row| (row.added, row.hidden))
                .collect::<Vec<_>>()
        })
    };
    let added = |rows: Vec<(bool, bool)>| rows.into_iter().filter(|row| row.0).collect::<Vec<_>>();
    let added_before = added(rows(window));
    assert!(!added_before.is_empty());
    assert!(rows(window).iter().any(|row| !row.0 && row.1));
    assert!(rows(window).iter().any(|row| !row.0 && !row.1));

    click(window, Role::Button, disable);
    assert!(rows(window).iter().filter(|row| !row.0).all(|row| row.1));
    assert_eq!(added(rows(window)), added_before);
    assert_eq!(focus_name(window), enable);
    window.simulate_keystrokes("enter");
    assert!(rows(window).iter().filter(|row| !row.0).all(|row| !row.1));
    assert_eq!(added(rows(window)), added_before);
    assert_eq!(focus_name(window), disable);

    for (connected, error) in [(false, None), (true, Some("Invalid settings")), (true, None)] {
        view.update(window, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.settings_error = error.map(str::to_owned);
            v.state.apply_snapshot(snapshot);
            v.state.connected = connected;
            cx.notify();
        });
        let usable = connected && error.is_none();
        assert_eq!(
            assert_window_tree(window).find(Role::Button, disable).unwrap().disabled,
            !usable
        );
    }
}

#[gpui::test]
fn disable_all_is_absent_when_the_harness_chooses_its_own_model(cx: &mut TestAppContext) {
    let (_, window) = open("harness-default", cx);
    click(window, Role::Tab, "Models");
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, "Disable all listed Models").is_none());
    assert!(tree.find(Role::Button, "Enable all listed Models").is_none());
}

#[gpui::test]
fn empty_project_limits_are_announced_only_when_the_settings_are_known(cx: &mut TestAppContext) {
    let (view, window) = open("project-limits", cx);
    click(window, Role::Button, "Manage");
    let status = "No project limits. All folders follow your delegation and harness settings.";
    assert!(assert_window_tree(window).find(Role::Status, status).is_none());
    for (connected, error) in [(true, None), (false, None), (true, Some("Invalid settings"))] {
        view.update(window, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.project_delegation.clear();
            snapshot.settings_error = error.map(str::to_owned);
            v.state.apply_snapshot(snapshot);
            v.state.connected = connected;
            cx.notify();
        });
        let tree = assert_window_tree(window);
        assert_eq!(
            tree.find(Role::Status, status).is_some_and(|item| !item.hidden),
            connected && error.is_none()
        );
    }
}

#[gpui::test]
fn manage_keeps_folder_rules_in_view_and_requires_confirmation_to_remove_one(cx: &mut TestAppContext) {
    let (view, window) = open("project-limits", cx);
    click(window, Role::Button, "Manage");
    let tree = assert_window_tree(window);
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let back = tree.find(Role::Button, "Back to Threads").unwrap().bounds.unwrap();
    let title = tree.find(Role::Heading, "Project limits").unwrap().bounds.unwrap();
    assert!(back.height() <= 28. * scale, "{back:?}");
    assert!(
        (back.y0 + back.y1 - title.y0 - title.y1).abs() <= 2. * scale,
        "{back:?} {title:?}"
    );
    let folder = tree.find(Role::TextInput, "Project folder").unwrap();
    assert!(!folder.hidden);
    let rule = "Allow Work (opencode-work) in /home/crowbar/Projects/tide";
    let allow = tree.find(Role::Switch, rule).unwrap();
    let accessible = crowbar_ui::capture_window_tree(window).unwrap();
    let work = accessible
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Switch && n.label() == Some(rule))
        .unwrap();
    assert_eq!(work.1.description(), Some("Not signed in"));
    assert!(!allow.hidden && !allow.disabled);
    assert_eq!(allow.toggled, Some(gpui::Toggled::True));
    click(window, Role::Switch, rule);
    let saved = |window: &mut VisualTestContext| {
        assert_window_tree(window)
            .find(Role::Status, "Saved project delegation limits.")
            .is_some()
    };
    assert!(saved(window));
    let tree = assert_window_tree(window);
    let notice = tree
        .find(Role::Status, "Saved project delegation limits.")
        .unwrap()
        .bounds
        .unwrap();
    let sidebar = tree.find(Role::Tab, "Threads").unwrap().bounds.unwrap();
    assert!(notice.x0 > sidebar.x1, "{notice:?} beside {sidebar:?}");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.project_folder_input
                .update(cx, |i, cx| i.set_text("/home/crowbar/another", cx));
        });
    });
    window.run_until_parked();
    assert!(!saved(window));
    view.read_with(window, |v, _| {
        let limits = &v.state.snapshot().project_delegation;
        assert!(!limits[0].allowed.contains("opencode-work"));
        assert!(limits[1].allowed.is_empty());
    });
    let remove = "Remove delegation limit on /home/crowbar/Projects/tide";
    click(window, Role::Button, remove);
    click(window, Role::Button, "Cancel");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.snapshot().project_delegation.len(), 2);
    });
    click(window, Role::Button, remove);
    click(window, Role::Button, "Remove limit");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.snapshot().project_delegation.len(), 1);
    });
    click(window, Role::Button, "Back to Threads");
    assert_eq!(focus_name(window), "Manage");
}

#[gpui::test]
fn dismissing_an_error_leaves_a_visible_focus_target_on_each_page(cx: &mut TestAppContext) {
    for (scene, target) in [
        ("harnesses", "Setup"),
        ("add-step-2", "Name"),
        ("threads", "Threads"),
        ("general", "General"),
    ] {
        let (view, window) = open(scene, cx);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.state.refusal_error = Some("Could not save the settings.".into());
                cx.notify();
            });
        });
        window.run_until_parked();
        click(window, Role::Button, "Dismiss");
        assert_eq!(focus_name(window), target, "{scene}");
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn adding_a_limit_or_dismissing_a_folder_error_keeps_the_keyboard_in_the_form(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-limits", cx);
    click(window, Role::Button, "Manage");
    let path = "/home/crowbar/Projects/another";
    for duplicate in [false, true] {
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.project_folder_input.update(cx, |i, cx| i.set_text(path, cx));
            });
        });
        window.run_until_parked();
        click(window, Role::Button, "Add limit");
        if duplicate {
            click(window, Role::Button, "Dismiss");
        }
        assert_eq!(focus_name(window), "Project folder");
        view.read_with(window, |v, cx| {
            assert_eq!(v.project_folder_input.read(cx).is_empty(), !duplicate);
        });
    }
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "Manage");
}

#[gpui::test]
fn project_switches_stay_beside_the_harnesses_on_wide_windows(cx: &mut TestAppContext) {
    let (_, window) = open("project-limits", cx);
    window.simulate_resize(size(px(1320.), px(864.)));
    window.run_until_parked();
    let origin = assert_window_tree(window)
        .find(Role::Heading, "Threads")
        .unwrap()
        .bounds
        .unwrap();
    click(window, Role::Button, "Manage");
    let tree = assert_window_tree(window);
    let folder = tree.find(Role::TextInput, "Project folder").unwrap().bounds.unwrap();
    assert!((folder.x0 - origin.x0).abs() < 1., "{origin:?} {folder:?}");
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let toggles = tree.controls.iter().filter(|c| c.role == Role::Switch);
    assert_eq!(toggles.clone().count(), 6);
    for toggle in toggles {
        let bounds = toggle.bounds.unwrap();
        let row = tree
            .controls
            .iter()
            .filter(|c| c.role == Role::ListItem)
            .filter_map(|c| c.bounds)
            .find(|row| row.y0 <= bounds.y0 && row.y1 >= bounds.y1)
            .unwrap();
        assert!(
            (120. ..=296.).contains(&((bounds.x0 - row.x0) / scale)),
            "{bounds:?} {row:?}"
        );
        assert!((row.x1 - bounds.x1).abs() < 24. * scale);
    }
}

#[gpui::test]
fn a_folder_switch_shows_the_local_rule_and_any_known_broader_block(cx: &mut TestAppContext) {
    let (view, window) = open("project-limits", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.delegation.disabled.insert("opencode-work".into());
            snapshot.project_delegation[0].allowed.remove("opencode");
            snapshot.project_delegation[1].allowed.insert("opencode".into());
            let mut sibling = snapshot.project_delegation[1].clone();
            sibling.folder = "/home/crowbar/Projects/tidepool".into();
            snapshot.project_delegation.push(sibling);
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    click(window, Role::Button, "Manage");
    let tree = assert_window_tree(window);
    let local = "Allow OpenCode (opencode) in /home/crowbar/Projects/tide/release. Blocked by /home/crowbar/Projects/tide. This switch changes only this limit.";
    let parent = tree.find(Role::Switch, local).unwrap();
    assert!(!parent.disabled);
    assert_eq!(parent.toggled, Some(gpui::Toggled::True));
    let folder = tree.find(Role::Heading, "/home/crowbar/Projects/tide/release").unwrap();
    let reason = tree
        .find(Role::Label, "Blocked by /home/crowbar/Projects/tide")
        .unwrap();
    assert!(!folder.hidden && !reason.hidden);
    assert!(folder.bounds.unwrap().x1 < reason.bounds.unwrap().x0);
    assert!(reason.bounds.unwrap().x1 < parent.bounds.unwrap().x0);
    let track = parent.bounds.unwrap();
    assert!(f64::midpoint(track.y0, track.y1) < reason.bounds.unwrap().y0);
    assert!(
        tree.find(
            Role::Switch,
            "Allow OpenCode (opencode) in /home/crowbar/Projects/tidepool"
        )
        .is_some()
    );
    let setup = "Allow Work (opencode-work) in /home/crowbar/Projects/tide/release. Delegation off in Setup";
    assert!(tree.find(Role::Switch, setup).unwrap().disabled);
    click(window, Role::Switch, local);
    view.read_with(window, |v, _| {
        let rules = &v.state.snapshot().project_delegation;
        assert!(!rules[1].allowed.contains("opencode"));
        assert!(rules[2].allowed.contains("opencode"));
    });
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            let mut ancestor = snapshot.project_delegation[0].clone();
            ancestor.folder = "/home/crowbar/Projects".into();
            snapshot.project_delegation.insert(0, ancestor);
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    window.run_until_parked();
    assert_eq!(
        assert_window_tree(window).find(Role::Switch, local).unwrap().toggled,
        Some(gpui::Toggled::False)
    );
}

#[gpui::test]
fn copy_retention_is_a_keyboard_choice_and_refresh_reads_the_current_period(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{CopyRetention, SetCopyRetention};
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("general", cx);
    let trigger = "Keep copies after integration";
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Status, "2.5 GiB on disk");
    assert_eq!(
        tree.assert_visible(Role::ComboBox, trigger).value.as_deref(),
        Some("Forever")
    );
    tab_to(window, trigger);
    window.simulate_keystrokes("enter tab");
    assert_eq!(focus_name(window), "Forever");
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), trigger);
    window.simulate_keystrokes("enter tab tab tab");
    assert_eq!(focus_name(window), "7 days");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), trigger);
    assert_eq!(
        assert_window_tree(window)
            .assert_visible(Role::ComboBox, trigger)
            .value
            .as_deref(),
        Some("7 days")
    );
    view.read_with(window, |v, _| {
        assert_eq!(v.backend.copy_storage().unwrap().retention, CopyRetention::SevenDays);
        v.backend
            .set_copy_retention(SetCopyRetention {
                expected: CopyRetention::SevenDays,
                retention: CopyRetention::NinetyDays,
            })
            .unwrap();
    });
    click(window, Role::ComboBox, trigger);
    click(window, Role::ListBoxOption, "1 day");
    let stale = assert_window_tree(window);
    stale.assert_visible(Role::Status, "Copy settings changed. Refresh and choose again.");
    let period = stale.assert_visible(Role::ComboBox, trigger);
    assert!(!period.disabled);
    assert_eq!(period.value.as_deref(), Some("90 days"));
    stale.assert_visible(Role::Status, "2.5 GiB on disk");
    click(window, Role::Button, "Refresh");
    let tree = assert_window_tree(window);
    assert_eq!(
        tree.assert_visible(Role::ComboBox, trigger).value.as_deref(),
        Some("90 days")
    );
    click(window, Role::ComboBox, trigger);
    click(window, Role::ListBoxOption, "Forever");
    view.read_with(window, |v, _| {
        assert_eq!(v.backend.copy_storage().unwrap().retention, CopyRetention::Forever);
    });
}

#[gpui::test]
fn a_slow_or_failed_storage_walk_cannot_prevent_choosing_forever(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::CopyRetention;
    for measuring in [true, false] {
        let (view, window) = open("copy-recovery", cx);
        view.update(window, |view, cx| {
            view.copies.total = None;
            if measuring {
                view.copies.measuring = Some(cx.spawn(async move |_, _| std::future::pending().await));
            } else {
                view.copies.error = Some("Measurement failed.".into());
            }
            cx.notify();
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        let trigger = "Keep copies after integration";
        let period = tree.assert_visible(Role::ComboBox, trigger);
        assert!(!period.disabled);
        assert_eq!(period.value.as_deref(), Some("7 days"));
        click(window, Role::ComboBox, trigger);
        click(window, Role::ListBoxOption, "Forever");
        view.read_with(window, |view, _| {
            assert_eq!(view.backend.copy_storage().unwrap().retention, CopyRetention::Forever);
        });
    }
}

#[gpui::test]
fn a_live_period_or_repaired_setting_survives_an_older_measurement(cx: &mut TestAppContext) {
    use crate::backend::LiveEvent;
    use crowbar_protocol::lever::CopyRetention;
    let (send, receive) = async_channel::unbounded();
    let (view, window) = open_with_events("general", Some(receive), cx);
    let trigger = "Keep copies after integration";
    let seq = view.read_with(window, |view, _| view.state.snapshot_seq);
    for (period, error, value) in [
        (CopyRetention::OneDay, None, "1 day"),
        (CopyRetention::Forever, Some("Check the settings file."), "Paused"),
        (CopyRetention::SevenDays, None, "7 days"),
    ] {
        let mut snapshot = view.read_with(window, |view, _| view.state.snapshot().clone());
        snapshot.settings_error = error.map(str::to_owned);
        snapshot.copy_retention = period;
        send.try_send(LiveEvent::Instances(Box::new(snapshot))).unwrap();
        window.run_until_parked();
        view.update(window, |view, cx| {
            view.state.apply_copy_retention(seq, CopyRetention::Forever);
            cx.notify();
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        let shown = tree.assert_visible(Role::ComboBox, trigger);
        assert_eq!(shown.disabled, error.is_some());
        assert_eq!(shown.value.as_deref(), Some(value));
    }
}

#[gpui::test]
fn explicitly_choosing_forever_checks_even_an_apparently_unchanged_period(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{CopyRetention, SetCopyRetention};
    let (view, window) = open("general", cx);
    view.read_with(window, |view, _| {
        view.backend
            .set_copy_retention(SetCopyRetention {
                expected: CopyRetention::Forever,
                retention: CopyRetention::OneDay,
            })
            .unwrap();
    });
    click(window, Role::ComboBox, "Keep copies after integration");
    click(window, Role::ListBoxOption, "Forever");
    assert_window_tree(window).assert_visible(Role::Status, "Copy settings changed. Refresh and choose again.");
}

#[gpui::test]
fn invalid_settings_pause_removal_but_leave_the_disk_measurement_available(cx: &mut TestAppContext) {
    let (_, window) = open("settings-error", cx);
    click(window, Role::Tab, "General");
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Status, "2.5 GiB on disk");
    assert!(!tree.assert_visible(Role::Button, "Refresh").disabled);
    let period = tree.assert_visible(Role::ComboBox, "Keep copies after integration");
    assert!(period.disabled);
    assert_eq!(period.value.as_deref(), Some("Paused"));
}

#[gpui::test]
fn incomplete_storage_explains_how_to_recover_preparations_and_review_backups(cx: &mut TestAppContext) {
    let (_, window) = open("copy-recovery", cx);
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Status, "2.5 GiB measured so far");
    for phrase in [
        "couldn’t measure",
        ".preparing-c-",
        ".git/lever-update",
        "restart Lever",
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.contains(phrase)),
            "{phrase}"
        );
    }
    assert!(!tree.assert_visible(Role::Button, "Refresh").disabled);
}

#[gpui::test]
fn general_changes_placement_and_width_independently(cx: &mut TestAppContext) {
    let (view, window) = open("general", cx);
    click(window, Role::ComboBox, "How the Agent's surface opens");
    click(window, Role::ListBoxOption, "Popped-out window");
    click(window, Role::ComboBox, "Agent's surface drawer width");
    click(window, Role::ListBoxOption, "Wide (48%)");
    view.read_with(window, |v, _| {
        assert!(v.state.drawer_place.popped);
        assert_eq!(v.state.drawer_place.fraction, Some(0.48));
    });
    click(window, Role::ComboBox, "How the Agent's surface opens");
    click(window, Role::ListBoxOption, "Docked drawer");
    view.read_with(window, |v, _| {
        assert!(!v.state.drawer_place.popped);
        assert_eq!(v.state.drawer_place.fraction, Some(0.48));
    });
}

pub(super) fn focus_name(window: &mut VisualTestContext) -> String {
    assert!(window.refresh().is_ok());
    window.run_until_parked();
    window.update(gpui::Window::simulate_next_frame);
    let tree = crowbar_ui::capture_window_tree(window).unwrap_or_else(|| panic!("no access tree"));
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap_or_else(|issues| panic!("invalid access tree: {issues:?}"));
    let focus = report
        .controls
        .iter()
        .find(|entry| entry.id == tree.focus)
        .unwrap_or_else(|| panic!("focus {:?} is outside the controls", tree.focus));
    assert!(
        !focus.hidden && focus.bounds.is_some(),
        "focused {} is off screen",
        focus.name
    );
    focus.name.clone()
}

#[gpui::test]
fn tab_reaches_the_last_folder_switch_and_returns_to_manage(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("project-limits", cx);
    click(window, Role::Button, "Manage");
    let last = "Allow Work (opencode-work) in /home/crowbar/Projects/tide/release";
    let mut seen = false;
    for _ in 0..20 {
        window.simulate_keystrokes("tab");
        window.run_until_parked();
        if focus_name(window) == last {
            seen = true;
            break;
        }
    }
    assert!(seen);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Manage");
}

#[gpui::test]
fn tab_reaches_setup_actions_and_restores_focus_on_cancel(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("harnesses", cx);
    click(window, Role::Button, "Add harness");
    assert_eq!(focus_name(window), "OpenCode");
    window.simulate_keystrokes("tab enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Claude Code");
    click(window, Role::Button, "Continue");
    assert_eq!(focus_name(window), "Name");
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Add harness");
}

#[gpui::test]
fn dismissing_or_choosing_an_option_returns_to_its_menu(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("general", cx);
    let trigger = "How the Agent's surface opens";
    click(window, Role::ComboBox, trigger);
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Docked drawer");
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), trigger);
    window.simulate_keystrokes("enter tab tab");
    assert_eq!(focus_name(window), "Popped-out window");
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), trigger);
}

#[gpui::test]
fn closing_with_unsaved_fields_moves_keyboard_navigation_out_of_an_open_menu(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("unsaved", cx);
    click(window, Role::Tab, "General");
    click(window, Role::ComboBox, "How the Agent's surface opens");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Docked drawer");
    window.simulate_keystrokes("ctrl-q");
    assert_eq!(focus_name(window), "Keep editing");
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Docked drawer")
            .is_none()
    );
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Discard & close");
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "How the Agent's surface opens");
}

#[gpui::test]
fn a_picker_leaves_rows_in_place_and_closes_when_focus_leaves_it(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("general", cx);
    let surface = "How the Agent's surface opens";
    let next = "Agent's surface drawer width";
    let initial = assert_window_tree(window);
    let below = initial.find(Role::ComboBox, next).unwrap().bounds.unwrap();
    click(window, Role::ComboBox, surface);
    let menu = assert_window_tree(window);
    let trigger = menu.find(Role::ComboBox, surface).unwrap().bounds.unwrap();
    let first = menu.find(Role::ListBoxOption, "Docked drawer").unwrap().bounds.unwrap();
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    assert_eq!(below, menu.find(Role::ComboBox, next).unwrap().bounds.unwrap());
    assert!((4. ..=12.).contains(&((first.y0 - trigger.y1) / scale)));
    window.simulate_keystrokes("tab shift-tab");
    assert_eq!(focus_name(window), surface);
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Docked drawer")
            .is_none()
    );
    window.simulate_keystrokes("enter tab tab tab");
    assert_eq!(focus_name(window), next);
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Docked drawer")
            .is_none()
    );
    click(window, Role::ComboBox, surface);
    click(window, Role::ComboBox, surface);
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Docked drawer")
            .is_none()
    );
    click(window, Role::ComboBox, surface);
    window.simulate_click(gpui::point(px(250.), px(325.)), gpui::Modifiers::none());
    window.run_until_parked();
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Docked drawer")
            .is_none()
    );
}

#[gpui::test]
fn tab_scrolls_an_open_model_menu_and_selects_the_last_choice(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let many = state_for_scene("many-models").unwrap();
            v.state.apply_offer(many.model_offer("opencode").unwrap().clone());
            cx.notify();
        });
    });
    let trigger = "Default Model for new threads";
    click(window, Role::ComboBox, trigger);
    let last = "Research 12 · Document analysis and retrieval";
    let menu = assert_window_tree(window);
    assert!(menu.find(Role::ListBoxOption, last).unwrap().hidden);
    for _ in 0..18 {
        window.simulate_keystrokes("tab");
        window.run_until_parked();
        if focus_name(window) == last {
            break;
        }
    }
    assert_eq!(focus_name(window), last);
    let menu = assert_window_tree(window);
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let bounds = menu.find(Role::ListBoxOption, last).unwrap().bounds.unwrap();
    assert!((bounds.y1 - bounds.y0) / scale >= 29.);
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), trigger);
    assert_eq!(
        assert_window_tree(window)
            .find(Role::ComboBox, trigger)
            .unwrap()
            .value
            .as_deref(),
        Some(last)
    );
}

#[gpui::test]
fn removing_a_limit_focuses_cancel_and_escape_returns_to_remove(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("project-limits", cx);
    click(window, Role::Button, "Manage");
    let remove = "Remove delegation limit on /home/crowbar/Projects/tide";
    click(window, Role::Button, remove);
    assert_eq!(focus_name(window), "Cancel");
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), remove);
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Cancel");
    window.simulate_keystrokes("tab enter");
    assert_eq!(focus_name(window), "Back to Threads");
}

#[gpui::test]
fn a_long_account_name_gets_room_to_wrap_at_the_minimum_width(cx: &mut TestAppContext) {
    let mut top = |scene| {
        let (_, window) = open(scene, cx);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let tree = assert_window_tree(window);
        let rail = tree
            .controls
            .iter()
            .find(|c| c.role == Role::ListItem && c.name.starts_with("OpenCode"))
            .unwrap()
            .bounds
            .unwrap();
        let tab = tree.find(Role::Tab, "Models").unwrap().bounds.unwrap();
        window.update(|w, _| w.remove_window());
        [tab.y0 / scale, (rail.y1 - rail.y0) / scale]
    };
    let normal = top("harnesses");
    let long = top("many-models");
    assert!((16. ..=30.).contains(&(long[0] - normal[0])), "{normal:?} {long:?}");
    assert!((16. ..=30.).contains(&(long[1] - normal[1])), "{normal:?} {long:?}");
}

#[gpui::test]
fn a_compact_model_list_keeps_the_first_five_choices_and_preferences_in_reach(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("many-models", cx);
    click(window, Role::Tab, "Models");
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let tree = assert_window_tree(window);
    let visible = tree
        .controls
        .iter()
        .filter(|c| {
            c.role == Role::Switch
                && c.name.starts_with("Show Model ")
                && c.bounds
                    .is_some_and(|b| b.height() >= 26. * scale && b.y1 <= 590. * scale)
        })
        .count();
    assert!(visible >= 5, "Only {visible} complete Model switches");
    let id = "local/research/document-analysis-and-retrieval-01";
    let label = tree.find(Role::Label, id).unwrap().bounds.unwrap();
    assert!(
        label.height() >= 30. * scale && label.y1 <= 590. * scale,
        "The first long identifier needs two complete lines: {label:?}"
    );
    let name = "Suggestions and compaction";
    assert_eq!(tree.find(Role::Button, name).unwrap().expanded, Some(false));
    click(window, Role::Button, name);
    let tree = assert_window_tree(window);
    assert_eq!(tree.find(Role::Button, name).unwrap().expanded, Some(true));
    assert!(!tree.find(Role::Switch, "Suggest next message").unwrap().hidden);
    assert!(!tree.find(Role::Button, "Background compaction Default").unwrap().hidden);
    window.simulate_keystrokes("enter");
    assert_eq!(
        assert_window_tree(window).find(Role::Button, name).unwrap().expanded,
        Some(false)
    );
    assert_eq!(focus_name(window), name);
}

#[gpui::test]
fn the_keyboard_reaches_reordering_and_removal_without_a_pointer(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("many-models", cx);
    click(window, Role::Tab, "Models");
    let target = "Move Model openai/gpt-5 up";
    for _ in 0..12 {
        window.simulate_keystrokes("tab");
        if focus_name(window) == target {
            break;
        }
    }
    assert_eq!(focus_name(window), target);
    window.simulate_keystrokes("space");
    assert_eq!(focus_name(window), "Move Model openai/gpt-5 down");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.resolved_models_for("opencode")[0].id, "openai/gpt-5");
    });
    let remove = "Remove added Model local/qwen-coder";
    for _ in 0..16 {
        window.simulate_keystrokes("tab");
        if focus_name(window) == remove {
            break;
        }
    }
    assert_eq!(focus_name(window), remove);
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Add Model");
    assert!(assert_window_tree(window).find(Role::Button, remove).is_none());
}

#[gpui::test]
fn reordering_a_model_keeps_its_arrow_and_identifier_in_view_at_both_edges(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("many-models", cx);
    click(window, Role::Tab, "Models");
    let model = "anthropic/claude-sonnet-4";
    let down = format!("Move Model {model} down");
    let up = format!("Move Model {model} up");
    for _ in 0..12 {
        window.simulate_keystrokes("tab");
        if focus_name(window) == down {
            break;
        }
    }
    assert_eq!(focus_name(window), down);
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let last = view.read_with(window, |v, _| v.state.resolved_models_for("opencode").len() - 1);
    let moving_down = (1..=last).map(|index| (index, if index == last { &up } else { &down }));
    let moving_up = (0..last)
        .rev()
        .map(|index| (index, if index == 0 { &down } else { &up }));
    for (index, expected) in moving_down.chain(moving_up) {
        window.simulate_keystrokes("space");
        let focus = focus_name(window);
        assert_eq!(&focus, expected);
        view.read_with(window, |v, _| {
            assert_eq!(v.state.resolved_models_for("opencode")[index].id, model);
        });
        let tree = assert_window_tree(window);
        let arrow = tree.find(Role::Button, &focus).unwrap().bounds.unwrap();
        let id = tree.find(Role::Label, model).unwrap().bounds.unwrap();
        assert!(
            arrow.height() >= 27. * scale && id.height() >= 15. * scale,
            "{index} {arrow:?} {id:?}"
        );
    }
}

#[gpui::test]
fn tab_scrolls_both_ways_in_the_model_list(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("many-models", cx);
    click(window, Role::Tab, "Models");
    let model_actions = |window: &mut VisualTestContext| {
        let tree = assert_window_tree(window);
        ["Refresh", "Add Model"].map(|title| {
            let action = tree.find(Role::Button, title).unwrap();
            assert!(!action.hidden, "{title}");
            action.bounds.unwrap()
        })
    };
    let toolbar = model_actions(window);
    let last = "Show Model local/research/document-analysis-and-retrieval-12";
    for (key, target) in [("tab", last), ("shift-tab", "Refresh"), ("tab", last)] {
        let mut seen = false;
        for _ in 0..74 {
            window.simulate_keystrokes(key);
            let name = focus_name(window);
            if name.starts_with("Show Model local/research/") && !name.ends_with("-12") {
                let scale = f64::from(window.update(|w, _| w.scale_factor()));
                let tree = assert_window_tree(window);
                let bounds = tree.find(Role::Switch, &name).unwrap().bounds.unwrap();
                assert!(bounds.y1 <= (640. - 20. - 12. - 18.) * scale, "{name} {bounds:?}");
                let id = name.trim_start_matches("Show Model ");
                let label = tree.find(Role::Label, id).unwrap().bounds.unwrap();
                assert!(label.y1 <= (640. - 20. - 12. - 16.) * scale, "{id} {label:?}");
            }
            if name == target {
                seen = true;
                break;
            }
        }
        assert!(seen, "{target}");
        assert_eq!(model_actions(window), toolbar);
    }
    click(window, Role::Button, "Add Model");
    let editor = assert_window_tree(window);
    let field = editor.find(Role::TextInput, "Model ID").unwrap();
    assert!(!field.hidden);
    assert_eq!(focus_name(window), "Model ID");
    assert!(field.bounds.unwrap().y0 >= toolbar[0].y1);
    click(window, Role::Button, "Cancel");
    assert_eq!(focus_name(window), "Add Model");
}

#[gpui::test]
fn cancelling_an_entry_cannot_carry_its_text_to_another_harness(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("harnesses", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Add variable");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.new_env_key_input.update(cx, |i, cx| i.set_text("EXAMPLE_NAME", cx));
            v.new_env_val_input.update(cx, |i, cx| i.set_text("example text", cx));
        });
    });
    window.simulate_keystrokes("escape");
    view.read_with(window, |v, cx| {
        assert!(v.new_env_key_input.read(cx).text().is_empty());
        assert!(v.new_env_val_input.read(cx).text().is_empty());
    });
    assert_eq!(focus_name(window), "Add variable");
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Add Model");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.new_model_id_input.update(cx, |i, cx| i.set_text("example/unit", cx));
            v.new_model_name_input.update(cx, |i, cx| i.set_text("Example", cx));
        });
    });
    let work = assert_window_tree(window)
        .controls
        .into_iter()
        .find(|x| x.role == Role::ListItem && x.name.starts_with("Work,"))
        .unwrap();
    click(window, Role::ListItem, &work.name);
    click(window, Role::Button, "Add Model");
    view.read_with(window, |v, cx| {
        assert_eq!(v.state.selected_id.as_deref(), Some("opencode-work"));
        assert!(v.new_model_id_input.read(cx).text().is_empty());
        assert!(v.new_model_name_input.read(cx).text().is_empty());
    });
    assert_eq!(focus_name(window), "Model ID");
}

#[gpui::test]
fn sign_in_and_the_list_of_available_models_are_independent(cx: &mut TestAppContext) {
    let (view, window) = open("sensitive-set", cx);
    let work = |window: &mut VisualTestContext| {
        let tree = assert_window_tree(window);
        let label = &tree
            .controls
            .iter()
            .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
            .unwrap()
            .name;
        let status = tree
            .find(Role::Status, label)
            .expect("detail repeats the selected account status");
        assert!(
            !status.hidden && status.bounds.unwrap().y1 <= tree.find(Role::Tab, "Setup").unwrap().bounds.unwrap().y0
        );
        label.clone()
    };
    let label = work(window);
    assert!(label.starts_with("Work, opencode-work, Signed in"), "{label}");
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Open Setup");
    assert_eq!(focus_name(window), "Setup");
    assert_eq!(
        assert_window_tree(window).find(Role::Tab, "Setup").unwrap().selected,
        Some(true)
    );
    let mut offer = view.read_with(window, |v, _| v.state.model_offer("opencode").unwrap().clone());
    offer.instance = Some("opencode-work".into());
    let models = std::mem::take(&mut offer.models);
    for (rows, empty) in [(vec![], true), (models, false)] {
        offer.models = rows;
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.state.apply_offer(offer.clone());
                cx.notify();
            });
        });
        window.run_until_parked();
        let label = work(window);
        assert!(label.contains("Signed in"), "{label}");
        assert_eq!(label.contains("No Models listed"), empty, "{label}");
    }
}

fn show_instances(
    view: &Entity<LeverSettingsView>,
    window: &mut VisualTestContext,
    change: impl Fn(&mut crowbar_protocol::lever::HarnessInstanceStatus),
) {
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.instances.iter_mut().for_each(&change);
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    window.run_until_parked();
}

#[gpui::test]
fn working_harnesses_show_their_own_status_before_any_model_list_arrives(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::InstanceState;
    for _ in 0..2 {
        let (view, window) = open("connecting", cx);
        let mut snapshot = state_for_scene("harnesses").unwrap().snapshot().clone();
        for instance in &mut snapshot.instances {
            instance.config.enabled = true;
            instance.installed = true;
            instance.state = InstanceState::SignedIn;
            instance.signed_in_as = None;
        }
        assert!(snapshot.instances.len() > 1);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.state.apply_snapshot(snapshot.clone());
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        for instance in &snapshot.instances {
            let config = &instance.config;
            assert!(view.read_with(window, |v, _| v.state.model_offer(&config.id).is_none()));
            let shown = format!("{}, {}, Signed in", config.name, config.id);
            assert!(
                tree.controls.iter().any(|c| c.role == Role::ListItem
                    && (c.name == shown || c.name.starts_with(&format!("{shown}, version ")))),
                "{shown}"
            );
        }
    }
}

#[gpui::test]
fn a_model_list_that_fails_to_load_says_so_beside_the_sign_in_until_it_loads(cx: &mut TestAppContext) {
    use crate::backend::BackendError;
    use crowbar_protocol::lever::InstanceState;
    let (view, window) = open("sensitive-set", cx);
    let label = |window: &mut VisualTestContext| {
        let tree = assert_window_tree(window);
        let row = tree
            .controls
            .iter()
            .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
            .unwrap();
        assert!(tree.find(Role::Status, &row.name).is_some());
        row.name.clone()
    };
    let load = |window: &mut VisualTestContext, result: Result<_, BackendError>| {
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                let query = v.state.model_query("opencode-work").unwrap();
                v.state.apply_models_result(&query, result, false);
                cx.notify();
            });
        });
        window.run_until_parked();
    };
    let offer = view.read_with(window, |v, _| v.state.model_offer("opencode").unwrap().clone());
    click(window, Role::Tab, "Models");
    for error in [
        BackendError::Transport("The harness stopped.".into()),
        BackendError::Disconnected("Lever did not answer.".into()),
    ] {
        load(window, Err(error));
        let shown = label(window);
        assert!(shown.contains("Models didn’t load · Signed in"), "{shown}");
        assert!(
            !assert_window_tree(window)
                .find(Role::Button, "Refresh")
                .unwrap()
                .disabled
        );
        load(window, Ok(offer.clone()));
        assert!(!label(window).contains("Models didn’t load"));
        load(window, Err(BackendError::Transport("The harness stopped.".into())));
        assert!(
            !label(window).contains("Models didn’t load"),
            "a list already here stays in use"
        );
        window.update(|_, cx| {
            view.update(cx, |v, _| {
                v.state.offers.get_mut("opencode-work").unwrap().models = None;
            });
        });
    }
    show_instances(&view, window, |i| i.state = InstanceState::NotSignedIn);
    show_instances(&view, window, |i| i.state = InstanceState::SignedIn);
    let shown = label(window);
    assert!(!shown.contains("Models didn’t load"), "{shown}");
}

#[gpui::test]
fn the_setup_page_names_the_access_source_only_when_it_sets_the_mode(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{AccessMode, AccessSource, HarnessKind, ModeInfo, Offer};
    use crowbar_ui::crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    cx.update(crate::bind_settings_keys);
    for theme in [nullkeel_dark(), nullkeel_light()] {
        let (view, window) = open("harnesses", cx);
        window.simulate_resize(size(px(720.), px(600.)));
        let text = "In your home folder, new threads use Auto from config.toml. Other folders can differ.";
        for pick in [false, true, false] {
            window.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.palette = crowbar_ui::UiPalette::from_theme(&theme);
                    v.sync_input_palettes(cx);
                    let mut snapshot = v.state.snapshot().clone();
                    let config = &mut snapshot.instances[0].config;
                    config.kind = HarnessKind::from_word("codex").unwrap();
                    config.name = "Codex".into();
                    let instance = Some(config.id.clone());
                    snapshot.new_thread.instance.clone_from(&instance);
                    snapshot.new_thread.mode = pick.then(|| AccessMode::AUTO.id());
                    v.state.apply_snapshot(snapshot);
                    v.state.apply_offer(Offer {
                        instance,
                        supported: true,
                        modes: vec![ModeInfo {
                            id: AccessMode::AUTO.id(),
                            name: AccessMode::AUTO.display_name(),
                        }],
                        access_source: Some(AccessSource::User),
                        ..Default::default()
                    });
                    cx.notify();
                });
            });
            window.run_until_parked();
            let tree = assert_window_tree(window);
            if pick {
                assert!(tree.find(Role::Status, text).is_none());
            } else {
                let bounds = tree.assert_visible(Role::Status, text).bounds.unwrap();
                let scale = f64::from(window.update(|w, _| w.scale_factor()));
                assert!(bounds.x0 >= 0. && bounds.x1 <= 720. * scale, "{bounds:?}");
            }
        }
        tab_to(window, "Setup");
        window.simulate_keystrokes("enter");
        assert_window_tree(window).assert_visible(Role::Status, text);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_pending_sign_in_check_waits_for_the_answer_before_offering_sign_in(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};
    let (view, window) = open("sensitive-set", cx);
    for (state, label, disabled) in [
        (InstanceState::CheckingSignIn, "Checking sign-in…", true),
        (InstanceState::SignInUnknown, "Sign-in unknown", true),
        (InstanceState::NotSignedIn, "Not signed in", false),
    ] {
        show_instances(&view, window, |i| {
            if i.config.id == "opencode-work" {
                i.config.kind = HarnessKind::Codex;
                i.signed_in_as = None;
                i.version = None;
                i.state = state;
            }
        });
        let tree = assert_window_tree(window);
        let shown = format!("Work, opencode-work, {label}");
        tree.assert_visible(Role::ListItem, &shown);
        tree.assert_visible(Role::Status, &shown);
        assert_eq!(tree.find(Role::Button, "Sign in").unwrap().disabled, disabled);
    }
}

#[gpui::test]
fn antigravity_shows_its_sign_in_and_the_button_that_changes_it(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};
    let (view, window) = open("sensitive-set", cx);
    for (state, label, button) in [
        (InstanceState::SignedIn, "Signed in", "Sign in again"),
        (InstanceState::NotSignedIn, "Not signed in", "Sign in"),
        (InstanceState::Ready, "Installed", "Sign in"),
    ] {
        show_instances(&view, window, |i| {
            if i.config.id == "opencode-work" {
                i.config.kind = HarnessKind::Antigravity;
                i.signed_in_as = None;
                i.version = None;
                i.state = state;
            }
        });
        let tree = assert_window_tree(window);
        let shown = format!("Work, opencode-work, {label}");
        assert!(tree.find(Role::ListItem, &shown).is_some(), "{shown}");
        assert!(tree.find(Role::Status, &shown).is_some(), "{shown}");
        assert!(!tree.find(Role::Button, button).unwrap().disabled, "{button}");
    }
}

#[gpui::test]
fn an_empty_model_list_links_to_setup_only_when_the_next_step_is_there(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::InstanceState;
    let (view, window) = open("sensitive-set", cx);
    click(window, Role::Tab, "Models");
    for (status, link) in [
        (InstanceState::Off, false),
        (InstanceState::UnsupportedVersion, false),
        (InstanceState::Locked, false),
        (InstanceState::NotInstalled, true),
        (InstanceState::CheckingSignIn, false),
        (InstanceState::SignInUnknown, false),
        (InstanceState::NotSignedIn, true),
        (InstanceState::SignedIn, true),
    ] {
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                let mut snapshot = v.state.snapshot().clone();
                let instance = snapshot
                    .instances
                    .iter_mut()
                    .find(|i| i.config.id == "opencode-work")
                    .unwrap();
                instance.config.enabled = status != InstanceState::Off;
                instance.installed = status != InstanceState::NotInstalled;
                instance.state = status;
                v.state.apply_snapshot(snapshot);
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        assert_eq!(tree.find(Role::Button, "Open Setup").is_some(), link, "{status:?}");
    }
}

#[gpui::test]
fn a_harness_that_chooses_its_own_model_does_not_prompt_for_one(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::Offer;
    let (view, window) = open("harness-default", cx);
    click(window, Role::Tab, "Models");
    for supported in [true, false, true] {
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.state.apply_offer(Offer {
                    instance: Some("example-acp".into()),
                    supported,
                    ..Offer::default()
                });
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        let label = &tree
            .controls
            .iter()
            .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
            .unwrap()
            .name;
        assert_eq!(label.contains("No Models listed"), supported, "{label}");
        assert!(label.contains("Ready"), "{label}");
        assert!(tree.find(Role::Status, label).is_some());
        assert_eq!(tree.find(Role::Button, "Add Model").is_some(), supported);
        assert!(tree.find(Role::Button, "Refresh").is_some());
        view.read_with(window, |v, _| {
            let hint = v.state.empty_models_hint(v.state.selected_instance().unwrap()).text;
            assert_eq!(hint.contains("chooses its own Model"), !supported, "{hint}");
        });
    }
}

#[gpui::test]
fn a_replacement_harness_starts_without_the_previous_model_restriction(cx: &mut TestAppContext) {
    let (view, window) = open("harness-default", cx);
    click(window, Role::Tab, "Models");
    assert!(assert_window_tree(window).find(Role::Button, "Add Model").is_none());
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            let mut replacement = v.state.instance("claude-code").unwrap().clone();
            replacement.config.id = "example-acp".into();
            replacement.builtin = false;
            assert!(!replacement.installed);
            *snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == "example-acp")
                .unwrap() = replacement;
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert!(
        !tree
            .find(Role::Button, "Add Model")
            .expect("Claude Code can add Models before installation")
            .disabled
    );
}

#[gpui::test]
fn removing_the_last_saved_model_focuses_refresh_when_the_harness_chooses(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::AddedModel;
    let (view, window) = open("harness-default", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            let instance = snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == "example-acp")
                .unwrap();
            instance.config.models.added.push(AddedModel {
                id: "local/sample".into(),
                name: "Sample".into(),
                provider: None,
                provider_name: None,
            });
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Remove added Model local/sample");
    assert_eq!(focus_name(window), "Refresh");
    assert!(
        assert_window_tree(window)
            .find(Role::Button, "Remove added Model local/sample")
            .is_none()
    );
}

#[gpui::test]
fn model_entry_groups_its_actions_and_returns_to_the_add_button(cx: &mut TestAppContext) {
    let (_, window) = open("harnesses", cx);
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Add Model");
    let tree = assert_window_tree(window);
    let id = tree.find(Role::TextInput, "Model ID").unwrap().bounds.unwrap();
    let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
    let add = tree.find(Role::Button, "Add").unwrap().bounds.unwrap();
    assert!((cancel.y0 - add.y0).abs() < 1. && (cancel.y1 - add.y1).abs() < 1. && cancel.x1 < add.x0);
    assert!(id.y0 <= cancel.y0 && add.y1 <= id.y1);
    click(window, Role::Button, "Cancel");
    assert_eq!(focus_name(window), "Add Model");
    assert!(assert_window_tree(window).find(Role::TextInput, "Model ID").is_none());
}

#[gpui::test]
fn required_fields_control_their_buttons_as_text_changes(cx: &mut TestAppContext) {
    for (scene, tab, start, submit) in [
        ("harnesses", "Models", "Add Model", "Add"),
        ("sensitive-set", "Environment", "Replace OPENAI_API_KEY", "Save secret"),
        ("harnesses", "Environment", "Add variable", "Add variable"),
        ("project-limits", "", "Manage", "Add limit"),
        ("add-step-3", "", "", "Add variable"),
    ] {
        let (view, window) = open(scene, cx);
        if !tab.is_empty() {
            click(window, Role::Tab, tab);
        }
        if !start.is_empty() {
            click(window, Role::Button, start);
        }
        let field = view.read_with(window, |v, _| match start {
            "Add Model" => v.new_model_id_input.clone(),
            "Replace OPENAI_API_KEY" => v.edit_secret_input.clone(),
            "Add variable" => v.new_env_key_input.clone(),
            "Manage" => v.project_folder_input.clone(),
            _ => v.wiz_new_env_key_input.clone(),
        });
        for text in ["", "EXAMPLE", ""] {
            window.update(|_, cx| field.update(cx, |i, cx| i.set_text(text, cx)));
            window.run_until_parked();
            let tree = assert_window_tree(window);
            let button = tree.find(Role::Button, submit).unwrap();
            assert_eq!(button.disabled, text.is_empty(), "{scene} {submit}");
        }
        if scene == "add-step-3" {
            click(window, Role::Switch, "Mark new wizard variable sensitive");
            window.update(|_, cx| field.update(cx, |i, cx| i.set_text("EXAMPLE_NAME", cx)));
            window.run_until_parked();
            assert!(assert_window_tree(window).find(Role::Button, submit).unwrap().disabled);
            click(window, Role::Button, "Add harness");
            assert_eq!(focus_name(window), "Secret value");
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn variable_storage_and_actions_stay_with_their_value(cx: &mut TestAppContext) {
    let (_, window) = open("add-step-3", cx);
    let tree = assert_window_tree(window);
    let value = tree.find(Role::TextInput, "Variable value").unwrap().bounds.unwrap();
    let choice = tree
        .find(Role::Switch, "Mark new wizard variable sensitive")
        .unwrap()
        .bounds
        .unwrap();
    let saved = tree
        .find(Role::Button, "Remove environment variable ANTHROPIC_BASE_URL")
        .unwrap()
        .bounds
        .unwrap();
    let add = tree.find(Role::Button, "Add variable").unwrap().bounds.unwrap();
    let create = tree.find(Role::Button, "Add harness").unwrap().bounds.unwrap();
    let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
    let back = tree.find(Role::Button, "Back").unwrap().bounds.unwrap();
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    assert!(choice.y0 > saved.y1 && choice.y1 < value.y0 && (choice.x1 - add.x1).abs() < 1.);
    assert!(value.x1 < add.x0 && value.y0 <= add.y0 && add.y1 <= value.y1);
    assert!(create.y0 - add.y1 >= 24. * scale && back.x0 - cancel.x1 >= 24. * scale);
    window.update(|w, _| w.remove_window());

    let (_, window) = open("sensitive-set", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Replace OPENAI_API_KEY");
    let editing = assert_window_tree(window);
    let cancel = editing
        .assert_visible(Role::Button, "Cancel editing OPENAI_API_KEY")
        .bounds
        .unwrap();
    let save = editing.find(Role::Button, "Save secret").unwrap().bounds.unwrap();
    assert!(cancel.x1 < save.x0 && cancel.y0 >= save.y0 && cancel.y1 <= save.y1);
    let remove = "Remove sensitive variable OPENAI_API_KEY";
    assert!(editing.find(Role::Button, remove).is_none());
    click(window, Role::Button, "Cancel editing OPENAI_API_KEY");
    assert_eq!(focus_name(window), "Replace OPENAI_API_KEY");
    assert!(assert_window_tree(window).find(Role::Button, remove).is_some());
}

#[gpui::test]
fn replacing_a_secret_stops_when_the_keyring_locks_lever_stops_or_the_target_changes(cx: &mut TestAppContext) {
    for scene in ["sensitive-locked", "stopped", "changed-program"] {
        let (view, window) = open("sensitive-set", cx);
        click(window, Role::Tab, "Environment");
        click(window, Role::Button, "Replace OPENAI_API_KEY");
        assert!(
            assert_window_tree(window)
                .find(Role::Button, "Save secret")
                .unwrap()
                .disabled
        );
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.edit_secret_input.update(cx, |i, cx| i.set_text("example text", cx));
                if scene == "stopped" {
                    v.state.apply_disconnected("Lever stopped.".into());
                } else if scene == "changed-program" {
                    let mut snapshot = v.state.snapshot().clone();
                    let target = snapshot
                        .instances
                        .iter_mut()
                        .find(|i| i.config.id == "opencode-work")
                        .unwrap();
                    target.config.program = "/opt/other/opencode".into();
                    v.state.apply_snapshot(snapshot);
                } else {
                    v.state
                        .apply_snapshot(state_for_scene(scene).unwrap().snapshot().clone());
                }
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        assert!(tree.find(Role::PasswordInput, "New secret value").is_none());
        assert_eq!(focus_name(window), "Environment");
        view.read_with(window, |v, cx| {
            assert!(v.edit_secret_input.read(cx).text().is_empty());
        });
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn plain_and_masked_placeholders_start_with_the_field_text(cx: &mut TestAppContext) {
    let (_, window) = open("sensitive-set", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Add variable");
    click(window, Role::Switch, "Mark environment variable sensitive");
    let tree = crowbar_ui::capture_window_tree(window).unwrap();
    for (role, label, placeholder) in [
        (Role::TextInput, "Variable name", "VARIABLE_NAME"),
        (Role::PasswordInput, "Secret value", "Secret value"),
    ] {
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == role && n.label() == Some(label))
            .unwrap();
        assert_eq!(node.placeholder(), Some(placeholder));
    }
}

#[gpui::test]
fn secret_values_are_masked_and_cannot_become_plain_text(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("sensitive-set", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Add variable");
    let sensitive = "Mark environment variable sensitive";
    click(window, Role::Switch, sensitive);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.new_env_secret_input
                .update(cx, |i, cx| i.set_text("example value", cx));
        });
    });
    let tree = assert_window_tree(window);
    let input = tree.find(Role::PasswordInput, "Secret value").unwrap();
    assert!(input.value.is_none());
    click(window, Role::Switch, sensitive);
    view.read_with(window, |v, cx| {
        assert!(v.new_env_secret_input.read(cx).text().is_empty());
        assert!(v.new_env_val_input.read(cx).text().is_empty());
    });
    window.update(|w, _| w.remove_window());
    let (_, window) = open("sensitive-locked", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Add variable");
    assert!(
        assert_window_tree(window)
            .find(Role::Switch, sensitive)
            .unwrap()
            .disabled
    );
}

#[gpui::test]
fn a_page_visit_preserves_an_unfinished_wizard_variable_and_clears_only_its_masked_value(cx: &mut TestAppContext) {
    for sensitive in [false, true] {
        let (view, window) = open("add-step-3", cx);
        if sensitive {
            click(window, Role::Switch, "Mark new wizard variable sensitive");
        }
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.wiz_new_env_key_input
                    .update(cx, |i, cx| i.set_text("EXAMPLE_NAME", cx));
                let field = if sensitive {
                    &v.wiz_new_env_secret_input
                } else {
                    &v.wiz_new_env_val_input
                };
                field.update(cx, |i, cx| i.set_text("example text", cx));
            });
        });
        click(window, Role::Tab, "Threads");
        click(window, Role::Tab, "Harnesses");
        view.read_with(window, |v, cx| {
            assert_eq!(v.wiz_new_env_sensitive, sensitive);
            assert_eq!(v.wiz_new_env_key_input.read(cx).text(), "EXAMPLE_NAME");
            assert!(v.wiz_new_env_secret_input.read(cx).text().is_empty());
            assert_eq!(
                v.wiz_new_env_val_input.read(cx).text(),
                if sensitive { "" } else { "example text" }
            );
        });
        click(window, Role::Button, "Add harness");
        view.read_with(window, |v, _| {
            let error = v.state.add_wizard.as_ref().unwrap().error.as_deref();
            assert_eq!(
                error,
                Some(if sensitive {
                    "Enter a secret value or clear the variable name."
                } else {
                    "Choose Add variable or clear the name and value."
                })
            );
        });
        assert_eq!(
            focus_name(window),
            if sensitive { "Secret value" } else { "Add variable" }
        );
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn the_wizard_asks_for_a_missing_name_before_offering_to_add_a_variable(cx: &mut TestAppContext) {
    let (view, window) = open("add-step-3", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.wiz_new_env_val_input.update(cx, |i, cx| i.set_text("lab", cx));
        });
    });
    click(window, Role::Button, "Add harness");
    assert_eq!(focus_name(window), "Variable name");
    let tree = assert_window_tree(window);
    assert!(
        tree.find(Role::Status, "Enter a variable name or clear the value.")
            .is_some()
    );
    assert!(tree.find(Role::Button, "Add variable").unwrap().disabled);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.wiz_new_env_key_input.update(cx, |i, cx| i.set_text("EXAMPLE", cx));
        });
    });
    window.run_until_parked();
    view.read_with(window, |v, _| {
        assert!(v.state.add_wizard.as_ref().unwrap().error.is_none());
    });
    let storage = "Mark new wizard variable sensitive";
    click(window, Role::Switch, storage);
    click(window, Role::Button, "Add harness");
    assert_eq!(focus_name(window), "Secret value");
    click(window, Role::Switch, storage);
    view.read_with(window, |v, _| {
        assert!(v.state.add_wizard.as_ref().unwrap().error.is_none());
    });
}

#[gpui::test]
fn a_wizard_variable_is_neither_dropped_nor_saved_until_added(cx: &mut TestAppContext) {
    let (view, window) = open("add-step-3", cx);
    click(window, Role::Button, "Remove environment variable ANTHROPIC_BASE_URL");
    assert_eq!(focus_name(window), "Variable name");
    click(window, Role::Switch, "Mark new wizard variable sensitive");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.wiz_new_env_key_input
                .update(cx, |i, cx| i.set_text("EXAMPLE_NAME", cx));
            v.wiz_new_env_secret_input
                .update(cx, |i, cx| i.set_text("example text", cx));
        });
    });
    click(window, Role::Button, "Add harness");
    view.read_with(window, |v, cx| {
        let wizard = v.state.add_wizard.as_ref().unwrap();
        assert!(wizard.error.is_some());
        assert!(wizard.sensitive_env.is_empty());
        assert!(!v.wiz_new_env_secret_input.read(cx).text().is_empty());
    });
    click(window, Role::Button, "Add variable");
    view.read_with(window, |v, cx| {
        let wizard = v.state.add_wizard.as_ref().unwrap();
        assert!(wizard.error.is_none());
        assert_eq!(wizard.sensitive_env[0].0, "EXAMPLE_NAME");
        assert!(v.wiz_new_env_secret_input.read(cx).text().is_empty());
    });
    click(window, Role::Button, "Add harness");
    let tree = assert_window_tree(window);
    let scale = f64::from(window.update(|w, _| w.scale_factor()));
    let field = tree.find(Role::TextInput, "Config folder").unwrap().bounds.unwrap();
    let browse = tree.find(Role::Button, "Browse for a config folder").unwrap();
    assert!(browse.bounds.unwrap().x1 - field.x0 >= 332. * scale, "{field:?}");
    let status = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("Claude Work"))
        .unwrap();
    assert!(status.bounds.unwrap().y1 <= tree.find(Role::Tab, "Setup").unwrap().bounds.unwrap().y0);
    view.read_with(window, |v, _| {
        let created = v.state.selected_instance().unwrap();
        assert_eq!(created.config.id, "claude-work");
        assert_eq!(created.sensitive_env_set, ["EXAMPLE_NAME"]);
        assert!(!created.config.env.contains_key("EXAMPLE_NAME"));
        assert!(!created.installed);
    });
}

#[gpui::test]
fn the_limits_on_delegates_are_chosen_from_a_list_and_say_what_they_do(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    let reach = |window: &mut VisualTestContext, name: &str| {
        for _ in 0..40 {
            window.simulate_keystrokes("tab");
            if focus_name(window) == name {
                return;
            }
        }
        panic!("{name} is out of reach of Tab");
    };
    let limits = |window: &mut VisualTestContext| {
        view.read_with(window, |v, _| {
            let delegation = &v.state.snapshot().delegation;
            (delegation.levels, delegation.active)
        })
    };
    let says = |window: &mut VisualTestContext, text: &str| {
        assert_window_tree(window)
            .controls
            .iter()
            .any(|control| control.name.contains(text))
    };
    assert_eq!(limits(window), (3, 8));
    reach(window, "Levels of delegates");
    window.simulate_keystrokes("enter");
    click(window, Role::ListBoxOption, "1 level");
    assert_eq!(limits(window), (1, 8));
    assert!(says(window, "Saved delegation settings."));
    reach(window, "Delegates at once");
    window.simulate_keystrokes("enter");
    for choice in ["1", "8", "16"] {
        let tree = assert_window_tree(window);
        assert!(!tree.find(Role::ListBoxOption, choice).unwrap().hidden, "{choice}");
    }
    click(window, Role::ListBoxOption, "16");
    assert_eq!(limits(window), (1, 16));
    reach(window, "Delegates per project");
    window.simulate_keystrokes("enter");
    click(window, Role::ListBoxOption, "2");
    assert_eq!(
        view.read_with(window, |v, _| v.state.snapshot().delegation.per_project),
        2
    );
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.settings_error = Some("Invalid settings".into());
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    window.run_until_parked();
    let tree = assert_window_tree(window);
    for name in ["Levels of delegates", "Delegates at once", "Delegates per project"] {
        assert!(tree.find(Role::ComboBox, name).unwrap().disabled, "{name}");
    }
}

#[gpui::test]
fn saving_a_switch_does_not_label_later_edits_or_another_page_as_saved(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    let saved = |window: &mut VisualTestContext| {
        assert_window_tree(window)
            .find(Role::Status, "Saved delegation settings.")
            .is_some()
    };
    click(window, Role::Switch, "Allow delegation to OpenCode");
    assert!(saved(window));
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.name_input.update(cx, |i, cx| i.set_text("Draft", cx));
        });
    });
    window.run_until_parked();
    assert!(!saved(window));
    click(window, Role::Switch, "Allow delegation to OpenCode");
    assert!(saved(window));
    click(window, Role::Tab, "Threads");
    assert!(!saved(window));
    click(window, Role::Tab, "Harnesses");
    assert!(!saved(window));
    assert!(
        assert_window_tree(window)
            .find(Role::Status, "Unsaved fields")
            .is_some()
    );
}

#[gpui::test]
fn setup_actions_keep_their_position_when_typing_and_discarding(cx: &mut TestAppContext) {
    for (width, height) in [(800., 640.), (980., 720.), (1320., 864.)] {
        let (view, window) = open("harnesses", cx);
        window.simulate_resize(size(px(width), px(height)));
        window.run_until_parked();
        let position = |w: &mut VisualTestContext, dirty: bool| {
            let tree = assert_window_tree(w);
            let save = tree.find(Role::Button, "Save").unwrap();
            assert!(!save.hidden);
            assert_eq!(save.disabled, !dirty);
            assert_eq!(tree.find(Role::Button, "Discard").is_some(), dirty);
            let hint = tree
                .find(Role::Status, "Switches save immediately. Use Save for text.")
                .unwrap()
                .bounds
                .unwrap();
            let switches = tree
                .find(Role::Switch, "OpenCode free hosted Models")
                .unwrap()
                .bounds
                .unwrap();
            let delegation = tree
                .find(Role::Switch, "Allow delegation to OpenCode")
                .unwrap()
                .bounds
                .unwrap();
            let name = tree.find(Role::Button, "Choose accent colour").unwrap().bounds.unwrap();
            assert!(hint.y1 <= delegation.y0 && delegation.y1 <= switches.y0 && switches.y1 <= name.y0);
            assert_eq!(tree.find(Role::Status, "Unsaved fields").is_some(), dirty);
            let reset = tree
                .find(Role::Button, "Reset OpenCode to defaults")
                .unwrap()
                .bounds
                .unwrap();
            (reset, save.bounds.unwrap())
        };
        let actions = position(window, false);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.name_input.update(cx, |i, cx| i.set_text("Working", cx));
            });
        });
        window.run_until_parked();
        assert_eq!(position(window, true), actions, "{width} × {height}");
        click(window, Role::Button, "Discard");
        assert_eq!(position(window, false), actions);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn setup_keeps_the_last_field_and_its_actions_visible_as_edits_arrive(cx: &mut TestAppContext) {
    for scene in ["harnesses", "unsaved"] {
        let (_, window) = open(scene, cx);
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let field = tree.find(Role::TextInput, "Launch arguments").unwrap().bounds.unwrap();
        assert!((field.y1 - field.y0) / scale >= 37., "{scene} {field:?}");
        let reset = tree
            .find(Role::Button, "Reset OpenCode to defaults")
            .unwrap()
            .bounds
            .unwrap();
        assert!(
            reset.y0 >= field.y1 && reset.y1 <= 640. * scale,
            "{scene} {field:?} {reset:?}"
        );
        if scene == "harnesses" {
            window.simulate_resize(size(px(1320.), px(864.)));
            window.run_until_parked();
            let wide = assert_window_tree(window);
            let arguments = wide.find(Role::TextInput, "Launch arguments").unwrap().bounds.unwrap();
            let reset = wide
                .find(Role::Button, "Reset OpenCode to defaults")
                .unwrap()
                .bounds
                .unwrap();
            assert!(reset.y0 >= arguments.y1 && reset.y0 - arguments.y1 <= 24. * scale);
            assert!(arguments.x1 - arguments.x0 <= 640. * scale);
        } else {
            let save = tree.find(Role::Button, "Save").unwrap().bounds.unwrap();
            assert!(save.y0 >= field.y1 && save.y1 <= 640. * scale);
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn an_uninstalled_harness_keeps_its_delegation_preference_separate_from_availability(cx: &mut TestAppContext) {
    let (view, window) = open("add-step-3", cx);
    click(window, Role::Button, "Add harness");
    let permission = "Allow delegation to Claude Work. Applies after installation.";
    let tree = assert_window_tree(window);
    assert_eq!(
        tree.find(Role::Switch, permission).unwrap().toggled,
        Some(gpui::Toggled::True)
    );
    let hit = tree.find(Role::Switch, permission).unwrap().bounds.unwrap();
    window.update(|w, _| {
        let painted = w.painted_quads();
        let at_switch = |q: &&gpui::Quad| {
            (f64::from(q.bounds.left().0) - hit.x0).abs() < 1.
                && (f64::from(q.bounds.size.width.0) - hit.width()).abs() < 1.
                && (f64::from(q.bounds.center().y.0) - hit.y0.midpoint(hit.y1)).abs() < 1.
        };
        let mut tracks = painted
            .iter()
            .filter(at_switch)
            .filter(|q| q.background.as_solid().is_some_and(|fill| fill.a > 0.))
            .peekable();
        assert!(tracks.peek().is_some());
        assert!(tracks.all(|q| f64::from(q.bounds.size.height.0) < hit.height()));
    });
    assert!(
        tree.find(Role::Status, "This switch saves immediately. Use Save for text.")
            .is_some()
    );
    assert!(tree.controls.iter().any(|item| item.role == Role::ListItem
        && item.name.starts_with("Claude Work,")
        && item.name.contains("Install needed")));
    click(window, Role::Switch, permission);
    assert_eq!(
        assert_window_tree(window)
            .find(Role::Switch, "Allow delegation to Claude Work")
            .unwrap()
            .toggled,
        Some(gpui::Toggled::False)
    );
    view.read_with(window, |v, _| {
        assert!(
            v.state
                .snapshot()
                .delegation
                .disabled
                .iter()
                .any(|id| id == "claude-work")
        );
        assert!(!v.state.selected_instance().unwrap().installed);
    });
}

#[gpui::test]
fn a_harness_without_model_selection_can_clear_both_pins(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{HarnessKind, Offer};
    let (view, window) = open("threads-titles", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            let harness = &mut snapshot.instances[0];
            harness.config.kind = HarnessKind::Acp;
            snapshot.titles.instance = Some(harness.config.id.clone());
            v.state.apply_snapshot(snapshot);
            v.state.apply_offer(Offer {
                instance: Some("opencode".into()),
                supported: false,
                ..Offer::default()
            });
            cx.notify();
        });
    });
    window.run_until_parked();
    let thread_model = "Default Model for new threads";
    let title_model = "Model that writes thread titles";
    for label in [thread_model, title_model] {
        click(window, Role::ComboBox, label);
        let tree = assert_window_tree(window);
        assert_eq!(
            tree.controls.iter().filter(|c| c.role == Role::ListBoxOption).count(),
            1
        );
        click(window, Role::ListBoxOption, "Harness default");
        let tree = assert_window_tree(window);
        let control = tree.find(Role::ComboBox, label).unwrap();
        assert_eq!(control.value.as_deref(), Some("Harness default"));
        assert!(control.disabled);
    }
    view.read_with(window, |v, _| {
        let snapshot = v.state.snapshot();
        assert!(snapshot.titles.model.is_none());
        assert!(snapshot.new_thread.model.is_none());
        assert!(snapshot.new_thread.effort.is_none());
    });
}

#[gpui::test]
fn a_saved_codex_mode_names_the_instance_it_applies_to(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{AccessMode, HarnessKind, ModeInfo, Offer};
    for (mode, label) in [(AccessMode::AUTO_ID, "Auto"), ("unrestricted", "Full access")] {
        let (view, window) = open("threads", cx);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                let mut snapshot = v.state.snapshot().clone();
                let config = &mut snapshot.instances[0].config;
                config.kind = HarnessKind::from_word("codex").unwrap();
                config.name = "Work".into();
                let instance = Some(config.id.clone());
                snapshot.new_thread.instance.clone_from(&instance);
                snapshot.new_thread.mode = Some(mode.into());
                v.state.apply_snapshot(snapshot);
                v.state.apply_offer(Offer {
                    instance,
                    supported: true,
                    modes: vec![ModeInfo {
                        id: mode.into(),
                        name: label.into(),
                    }],
                    ..Default::default()
                });
                cx.notify();
            });
        });
        window.run_until_parked();
        let trigger = "Default mode for new threads";
        let scoped = format!("{label} (Work only)");
        let tree = assert_window_tree(window);
        assert_eq!(
            tree.assert_visible(Role::ComboBox, trigger).value.as_deref(),
            Some(scoped.as_str())
        );
        click(window, Role::ComboBox, trigger);
        let menu = assert_window_tree(window);
        menu.assert_visible(Role::ListBoxOption, label);
        menu.assert_visible(Role::ListBoxOption, &scoped);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn keyboard_distinguishes_the_default_from_a_saved_auto_and_can_restore_it(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    cx.update(crate::bind_settings_keys);
    for theme in [nullkeel_dark(), nullkeel_light()] {
        let (view, window) = open("threads", cx);
        window.simulate_resize(size(px(720.), px(600.)));
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.palette = crowbar_ui::UiPalette::from_theme(&theme);
                v.sync_input_palettes(cx);
                let mut snapshot = v.state.snapshot().clone();
                snapshot.new_thread = Default::default();
                v.state.apply_snapshot(snapshot);
                cx.notify();
            });
        });
        window.run_until_parked();
        let trigger = "Default mode for new threads";
        tab_to(window, trigger);
        for (label, saved, keys) in [
            ("Auto (default)", None, "enter tab tab tab enter"),
            ("Auto", Some("auto"), "enter tab enter"),
            ("Auto (default)", None, "enter escape"),
        ] {
            let tree = assert_window_tree(window);
            let control = tree.assert_visible(Role::ComboBox, trigger);
            assert_eq!(control.value.as_deref(), Some(label));
            assert!(control.focused);
            let bounds = control.bounds.unwrap();
            let scale = f64::from(window.update(|w, _| w.scale_factor()));
            assert!(bounds.x0 >= 0. && bounds.x1 <= 720. * scale, "{bounds:?}");
            view.read_with(window, |v, _| {
                assert_eq!(v.state.snapshot().new_thread.mode.as_deref(), saved);
            });
            window.simulate_keystrokes(keys);
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn a_new_harness_keeps_its_own_model_and_permission_defaults(cx: &mut TestAppContext) {
    let (view, window) = open("threads", cx);
    let harness = "Default harness for new threads";
    let model = "Default Model for new threads";
    let tree = assert_window_tree(window);
    assert_eq!(
        tree.find(Role::ComboBox, model).unwrap().value.as_deref(),
        Some("Claude Sonnet 4 · Starred")
    );
    click(window, Role::ComboBox, harness);
    click(window, Role::ListBoxOption, "Work");
    view.read_with(window, |v, _| {
        let start = &v.state.snapshot().new_thread;
        assert_eq!(start.instance.as_deref(), Some("opencode-work"));
        assert!(start.model.is_none() && start.effort.is_none());
        assert_eq!(start.mode.as_deref(), Some("ask-first"));
    });
    let tree = assert_window_tree(window);
    assert_eq!(
        tree.find(Role::ComboBox, model).unwrap().value.as_deref(),
        Some("Last picked")
    );
    assert!(
        tree.find(Role::ComboBox, "Default effort for new threads")
            .unwrap()
            .disabled
    );
    click(window, Role::ComboBox, model);
    click(window, Role::ListBoxOption, "GPT-5");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.snapshot().new_thread.model.as_deref(), Some("openai/gpt-5"));
    });
    click(window, Role::ComboBox, "Default mode for new threads");
    click(window, Role::ListBoxOption, "Full access");
    click(window, Role::ComboBox, harness);
    click(window, Role::ListBoxOption, "Last picked");
    view.read_with(window, |v, _| {
        let start = &v.state.snapshot().new_thread;
        assert!(start.instance.is_none() && start.model.is_none() && start.effort.is_none());
        assert_eq!(start.mode.as_deref(), Some("full-access"));
    });
}

fn offer_with_switches(instance: &str, model: &str) -> crowbar_protocol::lever::Offer {
    use crowbar_protocol::lever::{ModelInfo, Offer, SwitchInfo};
    let offered = |id: &str, name: &str| SwitchInfo {
        id: id.into(),
        name: name.into(),
        description: format!("{name} uses more credits."),
    };
    Offer {
        instance: Some(instance.into()),
        supported: true,
        models: vec![
            ModelInfo {
                id: model.into(),
                name: "Writer".into(),
                switches: Some(vec![offered("fast", "Fast"), offered("deep", "Deep")]),
                ..Default::default()
            },
            ModelInfo {
                id: "plain".into(),
                name: "Plain".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

#[gpui::test]
fn new_thread_switches_follow_the_pinned_model_and_its_effort_stays(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    let saved = |window: &mut VisualTestContext| view.read_with(window, |v, _| v.state.snapshot().new_thread.clone());
    let before = saved(window);
    let (instance, model) = (before.instance.clone().unwrap(), before.model.clone().unwrap());
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.state.apply_offer(offer_with_switches(&instance, &model));
            cx.notify();
        });
    });
    window.run_until_parked();
    for (width, height) in [(1000., 760.), (560., 640.)] {
        window.simulate_resize(size(px(width), px(height)));
        window.run_until_parked();
        tab_to(window, "Fast for new threads");
        window.simulate_keystrokes("space");
        assert_eq!(focus_name(window), "Fast for new threads");
        assert_eq!(saved(window).switches, [("fast".to_owned(), true)].into());
        assert_eq!(saved(window).effort, before.effort);
        window.simulate_keystrokes("enter");
        assert!(saved(window).switches.is_empty());
    }
    click(window, Role::Switch, "Deep for new threads");
    assert_eq!(saved(window).switches, [("deep".to_owned(), true)].into());
    click(window, Role::ComboBox, "Default Model for new threads");
    click(window, Role::ListBoxOption, "Plain");
    assert!(saved(window).switches.is_empty());
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Switch, "Fast for new threads").is_none());
}

#[gpui::test]
fn thread_choices_identify_equal_names_and_offline_defaults(cx: &mut TestAppContext) {
    let (view, window) = open("threads", cx);
    let harness = "Default harness for new threads";
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.instances[0].config.name = "Work".into();
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    click(window, Role::ComboBox, harness);
    let tree = assert_window_tree(window);
    for option in ["Work · opencode", "Work · opencode-work"] {
        assert!(tree.find(Role::ListBoxOption, option).is_some(), "{option}");
    }
    click(window, Role::ListBoxOption, "Work · opencode-work");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            let instance = &mut snapshot.instances[2];
            instance.config.enabled = false;
            instance.state = crowbar_protocol::lever::InstanceState::Off;
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    assert_eq!(
        tree.find(Role::ComboBox, harness).unwrap().value.as_deref(),
        Some("Work · opencode-work · Off")
    );
}

#[gpui::test]
fn a_model_picker_distinguishes_providers_and_skips_hidden_models(cx: &mut TestAppContext) {
    let (view, window) = open("threads", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let offer = v.state.offers.get_mut("opencode").unwrap().models.as_mut().unwrap();
            for model in &mut offer.models {
                model.name = "Example".into();
            }
            cx.notify();
        });
    });
    click(window, Role::ComboBox, "Default Model for new threads");
    let tree = assert_window_tree(window);
    assert!(
        tree.find(Role::ListBoxOption, "Example · anthropic/claude-sonnet-4 · Starred")
            .is_some()
    );
    assert!(tree.find(Role::ListBoxOption, "Example · openai/gpt-4o-mini").is_none());
    click(window, Role::ListBoxOption, "Example · openai/gpt-5");
    view.read_with(window, |v, _| {
        assert_eq!(v.state.snapshot().new_thread.model.as_deref(), Some("openai/gpt-5"));
    });
}

#[gpui::test]
fn long_diagnostics_leave_room_for_the_current_task_and_its_actions(cx: &mut TestAppContext) {
    for (scene, actions) in [
        ("harnesses", &["Add harness", "Dismiss", "Cancel", "Remove"][..]),
        ("add-step-3", &["Cancel", "Back", "Add harness"][..]),
    ] {
        let (view, window) = open(scene, cx);
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                let detail = "A problem with the program in this folder. ".repeat(140);
                if let Some(wizard) = v.state.add_wizard.as_mut() {
                    wizard.error = Some(detail);
                } else {
                    v.state.refusal_error = Some(detail);
                    v.state.confirm = Some(crate::state::PendingConfirm::RemoveInstance {
                        id: "opencode-work".into(),
                        name: "Long name with spaces ".repeat(110),
                    });
                }
                cx.notify();
            });
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        if scene == "add-step-3" {
            assert!(!tree.find(Role::TextInput, "Program path").unwrap().hidden);
        }
        for &action in actions {
            let button = tree.find(Role::Button, action).unwrap();
            let b = button.bounds.unwrap_or_else(|| panic!("{scene} {action}"));
            assert!(
                !button.hidden && b.y0 >= 0. && b.y1 <= 640. * scale && b.x1 <= 800. * scale,
                "{scene} {action} {b:?}"
            );
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn saving_or_discarding_setup_returns_focus_to_the_current_tab(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    for (action, tab) in [("Discard", "Setup"), ("Save", "Models")] {
        let (_, window) = open("unsaved", cx);
        click(window, Role::Tab, tab);
        click(window, Role::Button, action);
        assert_eq!(focus_name(window), tab);
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn thread_defaults_fit_the_minimum_window_without_cutting_the_title_choices(cx: &mut TestAppContext) {
    for scene in ["threads", "threads-titles"] {
        let (_, window) = open(scene, cx);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let tree = assert_window_tree(window);
        for name in ["Harness that writes thread titles", "Model that writes thread titles"] {
            let control = tree.find(Role::ComboBox, name).unwrap();
            let b = control.bounds.unwrap();
            assert!(
                !control.hidden && b.height() >= 31. * scale && b.y1 <= 636. * scale,
                "{scene} {name} {b:?}"
            );
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn opening_a_picker_at_the_bottom_reveals_its_choices(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("threads-titles", cx);
    let name = "Harness that writes thread titles";
    click(window, Role::ComboBox, name);
    for open_again in [false, true] {
        if open_again {
            window.simulate_keystrokes("escape enter");
        }
        assert_eq!(focus_name(window), name);
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|w, _| w.scale_factor()));
        let choice = tree.find(Role::ListBoxOption, "Work").unwrap();
        assert!(
            !choice.hidden && choice.bounds.is_some_and(|b| b.y1 <= 640. * scale),
            "{:?}",
            choice.bounds
        );
    }
    click(window, Role::ListBoxOption, "Work");
    assert_eq!(focus_name(window), name);
    assert_eq!(
        assert_window_tree(window)
            .find(Role::ComboBox, name)
            .unwrap()
            .value
            .as_deref(),
        Some("Work")
    );
}

#[gpui::test]
fn clicking_the_active_page_keeps_an_open_entry(cx: &mut TestAppContext) {
    let (view, window) = open("sensitive-set", cx);
    click(window, Role::Tab, "Environment");
    click(window, Role::Button, "Add variable");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.new_env_key_input.update(cx, |i, cx| i.set_text("EXAMPLE_NAME", cx));
        });
    });
    click(window, Role::Tab, "Harnesses");
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::TextInput, "Variable name").is_some());
    view.read_with(window, |v, cx| {
        assert_eq!(v.new_env_key_input.read(cx).text(), "EXAMPLE_NAME");
    });
    click(window, Role::Tab, "Threads");
    view.read_with(window, |v, cx| assert!(v.new_env_key_input.read(cx).is_empty()));
}

#[gpui::test]
fn deleting_an_environment_variable_returns_focus_to_add(cx: &mut TestAppContext) {
    for action in [
        "Remove environment variable OPENAI_BASE_URL",
        "Remove sensitive variable OPENAI_API_KEY",
    ] {
        let (_, window) = open("sensitive-set", cx);
        click(window, Role::Tab, "Environment");
        click(window, Role::Button, action);
        assert_eq!(focus_name(window), "Add variable");
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn long_settings_paths_remain_available_in_a_narrow_window(cx: &mut TestAppContext) {
    let (view, window) = open("general", cx);
    let path = format!(
        "/home/crowbar/{}/{}",
        "some-directory/".repeat(22),
        crowbar_protocol::lever::SETTINGS_FILE_NAME
    );
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut snapshot = v.state.snapshot().clone();
            snapshot.settings_path = Some(path.clone());
            v.state.apply_snapshot(snapshot);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    let width = 800. * f64::from(window.update(|w, _| w.scale_factor()));
    let file = tree.find(Role::Status, &path).unwrap();
    assert!(!file.hidden && file.bounds.is_some_and(|b| b.x0 > width / 2. && b.x1 < width));
}

#[gpui::test]
fn model_refresh_only_marks_the_requested_instance_busy(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    click(window, Role::Tab, "Models");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            assert!(v.state.begin_model_refresh("opencode", true).is_some());
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, "Refreshing…").unwrap().disabled);
    let work = tree
        .controls
        .iter()
        .find(|c| c.role == Role::ListItem && c.name.starts_with("Work,"))
        .unwrap();
    click(window, Role::ListItem, &work.name);
    assert!(
        !assert_window_tree(window)
            .find(Role::Button, "Refresh")
            .unwrap()
            .disabled
    );
    click(window, Role::Button, "Refresh");
    view.read_with(window, |v, _| {
        assert!(v.state.offers["opencode"].refreshing);
        assert!(!v.state.offers["opencode-work"].refreshing);
        assert_eq!(v.state.notice.as_deref(), Some("Refreshed Models for Work."));
    });
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.state.apply_disconnected("Lever stopped.".into());
            cx.notify();
        });
    });
    assert!(
        assert_window_tree(window)
            .find(Role::Status, "Refreshed Models for Work.")
            .is_none()
    );
}

#[gpui::test]
fn suggestions_start_on_and_can_be_switched_off(cx: &mut TestAppContext) {
    let (_, window) = open("harnesses", cx);
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Suggestions and compaction");
    let label = "Suggest next message";
    for expected in [gpui::Toggled::True, gpui::Toggled::False] {
        assert_eq!(
            assert_window_tree(window).find(Role::Switch, label).unwrap().toggled,
            Some(expected)
        );
        click(window, Role::Switch, label);
    }
}

#[gpui::test]
fn background_compaction_uses_the_harness_default_until_changed(cx: &mut TestAppContext) {
    let (_, window) = open("harnesses", cx);
    click(window, Role::Tab, "Models");
    click(window, Role::Button, "Suggestions and compaction");
    let selected = |window: &mut VisualTestContext, name: &str| {
        let tree = assert_window_tree(window);
        tree.find(Role::Button, &format!("Background compaction {name}"))
            .unwrap()
            .selected
    };
    assert_eq!(selected(window, "Default"), Some(true));
    click(window, Role::Button, "Background compaction On");
    assert_eq!(selected(window, "On"), Some(true));
    assert_eq!(selected(window, "Default"), Some(false));
    click(window, Role::Button, "Background compaction Off");
    assert_eq!(selected(window, "Off"), Some(true));
    click(window, Role::Tab, "Setup");
    click(window, Role::Tab, "Models");
    assert_eq!(selected(window, "Off"), Some(true));
}

#[gpui::test]
fn project_budgets_have_keyboard_controls_for_the_default_and_unlimited_choices(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ResourceLimit::{Maximum, Unlimited};
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    tab_to(window, "CPU limit");
    for (control, option) in [("CPU limit", "25%"), ("Memory limit", "256 MiB")] {
        assert_eq!(focus_name(window), control);
        window.simulate_keystrokes("enter tab tab");
        assert_eq!(focus_name(window), option);
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        assert_eq!(focus_name(window), control);
        window.simulate_keystrokes("tab");
    }
    view.read_with(window, |v, _| {
        let budget = v.state.snapshot().delegation.resources.for_project("first");
        assert_eq!(budget.cpu_percent, Maximum(25));
        assert_eq!(budget.memory_mib, Maximum(256));
    });
    window.simulate_keystrokes("shift-tab enter tab enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Memory limit");
    view.read_with(window, |v, _| {
        let budget = v.state.snapshot().delegation.resources.for_project("first");
        assert_eq!(budget.cpu_percent, Maximum(25));
        assert_eq!(budget.memory_mib, Unlimited);
    });
}

#[gpui::test]
fn project_preferences_are_keyboard_accessible_and_retain_the_selected_folder(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{ProjectStart, ProjectSummary};
    cx.update(crate::bind_settings_keys);
    let mut state = state_for_scene("threads").unwrap();
    state.page = crate::state::PageId::Projects;
    let (view, window) = cx.add_window_view(|w, cx| {
        let (backend, providers) = GalleryBackend::for_scene("project-limits");
        LeverSettingsView::new(state, providers, Arc::new(backend), None, Some("second".into()), w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.projects.replace(Ok(["first", "second"]
                .into_iter()
                .map(|id| ProjectSummary {
                    archive: None,
                    id: id.into(),
                    name: "Book".into(),
                    primary: format!("/projects/{id}/Book"),
                    folders: vec![],
                    folder_identities: Default::default(),
                    start: ProjectStart::default(),
                    pinned: false,
                    icon: Default::default(),
                })
                .collect()));
            cx.notify();
        });
    });
    window.run_until_parked();
    let tree = assert_window_tree(window);
    for field in [
        "Project",
        "Project Harness",
        "Project Model",
        "Project Effort",
        "Project Mode",
    ] {
        let control = tree.find(Role::ComboBox, field).unwrap();
        assert!(!control.disabled && !control.hidden, "{field}");
    }
    view.read_with(window, |v, _| assert!(v.projects.choices.is_none()));
    let description = |window: &mut VisualTestContext, label: &str| {
        let accessible = crowbar_ui::capture_window_tree(window).unwrap();
        accessible
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ComboBox && node.label() == Some(label))
            .unwrap()
            .1
            .description()
            .unwrap()
            .to_string()
    };
    assert_eq!(description(window, "Project"), "/projects/second/Book");
    assert_eq!(description(window, "Project Model"), "Lever Settings");
    assert_eq!(focus_name(window), "Project");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Check choices");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Project Harness");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Project Model");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    assert!(assert_window_tree(window).find(Role::ListBoxOption, "GPT-5").is_some());
    window.simulate_keystrokes("tab tab tab");
    assert_eq!(focus_name(window), "GPT-5");
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Project Model");
    assert!(description(window, "Project Model").starts_with("This project"));
    assert!(description(window, "Project Harness").starts_with("This project"));
    click(window, Role::ComboBox, "Project Harness");
    click(window, Role::ListBoxOption, "Use Lever Settings");
    assert!(
        assert_window_tree(window)
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("Reset") && c.name.contains("Model") && !c.hidden)
    );
    click(window, Role::ComboBox, "Project Model");
    view.read_with(window, |v, _| {
        assert_eq!(
            v.projects.current().unwrap().start.model.as_deref(),
            Some("openai/gpt-5")
        );
        assert!(v.projects.items[0].start.is_empty());
    });
    window.simulate_keystrokes("tab enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), "Project Model");
    assert_eq!(description(window, "Project Model"), "Lever Settings");
    click(window, Role::ComboBox, "Project Mode");
    assert!(
        assert_window_tree(window)
            .find(Role::ListBoxOption, "Full access")
            .is_none()
    );
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "Project Mode");
    let limit = "Delegates at once in this project";
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), limit);
    assert!(description(window, limit).starts_with("Lever Settings"));
    window.simulate_keystrokes("enter tab tab enter");
    window.run_until_parked();
    assert_eq!(focus_name(window), limit);
    assert!(description(window, limit).starts_with("This project"));
    view.read_with(window, |v, _| {
        assert_eq!(v.state.snapshot().delegation.project_limit("second"), 1);
        assert_eq!(v.state.snapshot().delegation.project_limit("first"), 8);
    });
    window.simulate_keystrokes("enter tab enter");
    window.run_until_parked();
    assert!(description(window, limit).starts_with("Lever Settings"));
    for control in ["CPU limit", "Memory limit"] {
        window.simulate_keystrokes("tab");
        assert_eq!(focus_name(window), control);
        assert!(description(window, control).starts_with("Lever Settings"));
        window.simulate_keystrokes("enter tab");
        let inherited = "Use Lever Settings (No limit)";
        assert_eq!(focus_name(window), inherited);
        let tree = assert_window_tree(window);
        let trigger = tree.find(Role::ComboBox, control).unwrap().bounds.unwrap();
        let option = tree.find(Role::ListBoxOption, inherited).unwrap().bounds.unwrap();
        assert!(option.width() > trigger.width(), "{option:?} {trigger:?}");
        assert!(option.x0 >= 0. && option.x1 <= trigger.x1);
        window.simulate_keystrokes("tab tab enter");
        window.run_until_parked();
        assert_eq!(focus_name(window), control);
        assert!(description(window, control).starts_with("This project"));
    }
    view.read_with(window, |v, _| {
        let budgets = &v.state.snapshot().delegation.resources;
        assert_eq!(budgets.for_project("second").cpu_label(), "25%");
        assert_eq!(budgets.for_project("second").memory_label(), "256 MiB");
        assert_eq!(budgets.for_project("first"), Default::default());
    });
    window.simulate_keystrokes("enter tab enter");
    window.run_until_parked();
    assert!(description(window, "Memory limit").starts_with("Lever Settings"));
    assert!(description(window, "CPU limit").starts_with("This project"));
    tab_to(window, "Project");
    window.run_until_parked();
    click(window, Role::ComboBox, "Project");
    click(window, Role::ListBoxOption, "/projects/first/Book");
    assert_eq!(description(window, "Project"), "/projects/first/Book");
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.projects.items[0].start.instance = Some("missing".into());
            cx.notify();
        });
    });
    window.run_until_parked();
    assert!(
        assert_window_tree(window)
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("Harness missing is unavailable") && !c.hidden)
    );
    click(window, Role::ComboBox, "Project Harness");
    click(window, Role::ListBoxOption, "Use Lever Settings");
    view.read_with(window, |v, _| assert!(v.projects.current().unwrap().start.is_empty()));
}

#[gpui::test]
fn provider_watch_keeps_valid_unicode_names_and_model_ids_intact(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::{MAX_MODEL_ID_CHARS, MAX_PROVIDER_NAME_CHARS};
    let (view, window) = open("providers-configured", cx);
    let name = "🎨".repeat(MAX_PROVIDER_NAME_CHARS);
    let model = "🌲".repeat(MAX_MODEL_ID_CHARS);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut status = v.providers.status.clone();
            let provider = &mut status.image_generation.providers[0];
            provider.name = name.clone();
            provider.default_model = model.clone();
            v.apply_provider_update(status, cx);
            cx.notify();
        });
    });
    window.run_until_parked();
    view.read_with(window, |v, cx| {
        assert_eq!(v.provider_name_input.read(cx).text(), name);
        assert_eq!(v.provider_model_id_input.read(cx).text(), model);
        assert!(!v.providers.draft_is_dirty());
    });
}

#[gpui::test]
fn provider_watch_keeps_keyboard_focus_on_the_same_capability_choice(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("capabilities-ambiguous", cx);
    let label = "Provider · OpenAI Images / gpt-image-1";
    tab_to(window, label);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut status = v.providers.status.clone();
            status.image_generation.harnesses.clear();
            v.apply_provider_update(status, cx);
            cx.notify();
        });
    });
    assert_eq!(focus_name(window), label);
    window.simulate_keystrokes("space");
    assert_eq!(
        assert_window_tree(window)
            .find(Role::RadioButton, label)
            .unwrap()
            .selected,
        Some(true)
    );
}

#[gpui::test]
fn provider_close_names_both_unsaved_drafts(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (_, window) = open("unsaved", cx);
    click(window, Role::Tab, "Providers");
    tab_to(window, "Provider name");
    window.simulate_input(" work");
    window.simulate_keystrokes("ctrl-q");
    assert_eq!(focus_name(window), "Keep editing");
    assert!(
        assert_window_tree(window)
            .find(Role::Status, "You have unsaved harness and Provider edits.")
            .is_some()
    );
}

#[gpui::test]
fn provider_limits_leave_the_harness_model_name_capacity_intact(cx: &mut TestAppContext) {
    let (view, window) = open("harnesses", cx);
    let name = "m".repeat(120);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.new_model_name_input.update(cx, |i, cx| i.set_text(&name, cx));
        });
    });
    view.read_with(window, |v, cx| assert_eq!(v.new_model_name_input.read(cx).text(), name));
}

#[gpui::test]
fn provider_choices_keep_the_pinned_harness_visible_until_it_is_ready(cx: &mut TestAppContext) {
    let (view, window) = open("capabilities-harness", cx);
    assert!(
        assert_window_tree(window)
            .find(
                Role::Status,
                "Image generation uses Harness · Antigravity / gemini-4-neon."
            )
            .is_some()
    );
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut status = v.providers.status.clone();
            status.image_generation.harnesses[0].ready = false;
            status.image_generation.state = crowbar_protocol::lever::CapabilityAvailability::Unavailable;
            status.image_generation.reason = Some("Sign in to Antigravity.".into());
            status.image_generation.resolved = None;
            v.apply_provider_update(status, cx);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Status, "Sign in to Antigravity.").is_some());
    assert_eq!(
        tree.find(Role::RadioButton, "Harness · Antigravity (not ready)")
            .unwrap()
            .selected,
        Some(true)
    );
}

#[test]
fn the_next_provider_watch_can_select_a_newly_saved_provider_after_an_unrelated_update() {
    let (_, mut state) = GalleryBackend::for_scene("providers-configured");
    let mut complete = state.status.clone();
    let new = state.status.image_generation.providers.pop().unwrap();
    state.begin_change();
    state.apply_status(state.status.clone());
    state.finish_change(Some(complete.clone()));
    state.select(Some(new.id.clone()));
    complete.image_generation.providers[0].name = "Side edit".into();
    state.apply_status(complete);
    assert_eq!(state.selected_status(), Some(&new));
}

#[gpui::test]
fn provider_choices_identify_a_disabled_pin_without_offering_it_as_a_target(cx: &mut TestAppContext) {
    let (view, window) = open("capabilities-provider", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut status = v.providers.status.clone();
            let image = &mut status.image_generation;
            image.providers[0].enabled = false;
            image.state = crowbar_protocol::lever::CapabilityAvailability::Unavailable;
            image.reason = Some("The Provider is disabled.".into());
            image.resolved = None;
            v.apply_provider_update(status, cx);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    let pin = tree
        .find(Role::RadioButton, "Provider · OpenAI Images / gpt-image-1 (disabled)")
        .unwrap();
    assert_eq!(pin.selected, Some(true));
    assert!(pin.disabled);
}

#[gpui::test]
fn a_key_clear_for_the_old_address_cannot_disable_auth_at_the_new_one(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-configured", cx);
    click(window, Role::Button, "Clear API key");
    window.update(|_, cx| {
        view.read(cx).provider_base_url_input.clone().update(cx, |i, cx| {
            i.set_text("https://images.example.org", cx);
        });
    });
    assert!(
        assert_window_tree(window)
            .find(Role::Button, "Clear API key")
            .unwrap()
            .disabled
    );
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    view.read_with(window, |v, _| {
        let provider = v.providers.selected_status().unwrap();
        assert_eq!(provider.base_url, "https://images.example.org");
        assert_eq!(provider.key_status, crowbar_protocol::lever::ProviderKeyStatus::NotSet);
        assert!(provider.api_key_secret.is_some());
    });
}

#[gpui::test]
fn a_pinned_harness_outside_the_enabled_list_keeps_its_selection(cx: &mut TestAppContext) {
    let (view, window) = open("capabilities-harness", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut status = v.providers.status.clone();
            let image = &mut status.image_generation;
            image.harnesses.clear();
            image.state = crowbar_protocol::lever::CapabilityAvailability::Unavailable;
            image.resolved = None;
            v.apply_provider_update(status, cx);
            cx.notify();
        });
    });
    let tree = assert_window_tree(window);
    let pin = tree
        .controls
        .iter()
        .find(|c| c.role == Role::RadioButton && c.selected == Some(true))
        .unwrap();
    assert!(pin.disabled);
    assert_eq!(pin.name.to_lowercase(), "harness · antigravity (unavailable)");
}

#[gpui::test]
fn restoring_a_saved_address_preserves_its_key_after_disabling_auth_elsewhere(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ProviderKeyStatus;
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-empty", cx);
    tab_to(window, "Add OpenAI Images");
    window.simulate_keystrokes("enter");
    let set_address = |window: &mut VisualTestContext, url: &str| {
        window.update(|_, cx| {
            view.read(cx)
                .provider_base_url_input
                .clone()
                .update(cx, |i, cx| i.set_text(url, cx));
        });
    };
    let saved = "https://images.example.org";
    set_address(window, saved);
    tab_to(window, "Provider API key");
    window.simulate_input("sample");
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    view.read_with(window, |v, _| {
        assert_eq!(
            v.providers.selected_status().unwrap().key_status,
            ProviderKeyStatus::Set
        );
    });
    set_address(window, "https://other.example.org");
    tab_to(window, "Require an API key");
    window.simulate_keystrokes("space");
    view.read_with(window, |v, _| {
        assert!(!v.providers.draft.as_ref().unwrap().needs_secret());
    });
    set_address(window, saved);
    assert!(
        assert_window_tree(window)
            .find(Role::Switch, "Require an API key")
            .is_none()
    );
    tab_to(window, "Provider name");
    window.simulate_input(" renamed");
    tab_to(window, "Save Provider");
    window.simulate_keystrokes("enter");
    view.read_with(window, |v, _| {
        let provider = v.providers.selected_status().unwrap();
        assert_eq!(provider.base_url, saved);
        assert_eq!(provider.key_status, ProviderKeyStatus::Set);
        assert!(provider.api_key_secret.is_some());
    });
}

fn project_image_text(window: &mut VisualTestContext, prefix: &str) -> String {
    window.run_until_parked();
    assert_window_tree(window)
        .controls
        .into_iter()
        .find(|c| c.role == Role::Status && !c.hidden && c.name.starts_with(prefix))
        .unwrap_or_else(|| panic!("No visible {prefix} status"))
        .name
}

#[gpui::test]
fn project_capability_gallery_shows_the_local_choice_and_every_effective_limit(cx: &mut TestAppContext) {
    for (scene, inherited, effective, choice) in [
        (
            "project-capabilities",
            "Only Provider · Studio, Harness · Antigravity",
            "Only Provider · Studio\nProvider · Studio / illustrator",
            "Choose allowed targets",
        ),
        ("project-capabilities-off", "Off", "Off", "Choose allowed targets"),
        (
            "project-capabilities-missing",
            "Provider · absent (missing)",
            "Provider · absent (missing)\nNo allowed target is ready.",
            "Inherit",
        ),
    ] {
        let (_, window) = open(scene, cx);
        assert_eq!(
            project_image_text(window, "Inherited"),
            format!("Inherited from /projects/tide · {inherited}")
        );
        assert_eq!(
            project_image_text(window, "Effective"),
            format!("Effective · {effective}")
        );
        let tree = assert_window_tree(window);
        assert_eq!(
            tree.find(Role::ComboBox, "This folder").unwrap().value.as_deref(),
            Some(choice)
        );
        assert_eq!(
            tree.find(Role::ComboBox, "Folder").unwrap().value.as_deref(),
            Some("/projects/tide/release")
        );
        if choice == "Choose allowed targets" {
            for (target, blocked) in [("OpenAI Images", true), ("Studio", inherited == "Off")] {
                let hint = if blocked {
                    ". Blocked by an enclosing folder"
                } else {
                    ""
                };
                let label = format!("Allow Provider · {target}{hint}");
                assert_eq!(
                    tree.find(Role::Switch, &label).unwrap().toggled,
                    Some(gpui::Toggled::True),
                    "{scene} {label}"
                );
            }
        }
        let width = 800. * f64::from(window.update(|w, _| w.scale_factor()));
        for control in tree.controls.iter().filter(|control| !control.hidden) {
            if let Some(bounds) = control.bounds {
                assert!(
                    bounds.x0 >= 0. && bounds.x1 <= width,
                    "{scene} {} {bounds:?}",
                    control.name
                );
            }
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn project_capability_limits_distinguish_harnesses_with_the_same_name(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-capabilities", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut changed = v.providers.status.clone();
            let mut second = changed.image_generation.harnesses[0].clone();
            second.instance = "studio-agy".into();
            changed.image_generation.harnesses.push(second);
            v.apply_provider_update(changed, cx);
            cx.notify();
        });
    });
    assert!(project_image_text(window, "Inherited").contains("Harness · Antigravity · antigravity"));
    for id in ["antigravity", "studio-agy"] {
        let name = format!("Allow Harness · Antigravity · {id}");
        assert!(assert_window_tree(window).find(Role::Switch, &name).is_some());
    }
    window.simulate_keystrokes("tab enter");
    tab_to(window, "Harness · Antigravity · antigravity");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Harness · Antigravity · studio-agy");
}

#[gpui::test]
fn project_capability_watch_refreshes_limits_and_explains_unavailable_controls(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::ProjectCapabilityRule;
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-capabilities", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let before = v.providers.status.project_capabilities.clone();
            let mut changed = before.clone();
            changed[0].image_generation = ProjectCapabilityRule::Off {};
            let update = v.backend.set_project_capabilities(before, changed).unwrap();
            v.apply_provider_update(update, cx);
            cx.notify();
        });
    });
    assert_eq!(
        project_image_text(window, "Inherited"),
        "Inherited from /projects/tide · Off"
    );
    assert_eq!(project_image_text(window, "Effective"), "Effective · Off");
    window.simulate_keystrokes("escape");
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.projects.replace(Ok(Vec::new()));
            cx.notify();
        });
    });
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Folder");
    assert_eq!(
        project_image_text(window, "Inherited"),
        "Inherited · No enclosing folder limits"
    );
    assert_eq!(project_image_text(window, "Effective"), "Effective · Off");
    let error = "Unlock the keyring to finish removing a Provider key.";
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            let mut changed = v.providers.status.clone();
            changed.settings_error = Some(error.into());
            v.apply_provider_update(changed, cx);
            cx.notify();
        });
    });
    assert_eq!(project_image_text(window, "Unlock"), error);
    assert!(
        assert_window_tree(window)
            .find(Role::ComboBox, "This folder")
            .unwrap()
            .disabled
    );
}

#[gpui::test]
fn project_capability_keyboard_edits_and_resets_a_limit_without_widening_its_parent(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-capabilities", cx);
    assert_eq!(focus_name(window), "Folder");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "This folder");
    window.simulate_keystrokes("enter tab");
    assert_eq!(focus_name(window), "Inherit");
    let tree = assert_window_tree(window);
    let trigger = tree.find(Role::ComboBox, "This folder").unwrap().bounds.unwrap();
    let option = tree.find(Role::ListBoxOption, "Inherit").unwrap().bounds.unwrap();
    assert!(option.width() > trigger.width(), "{option:?} {trigger:?}");
    assert!(option.x0 >= 0. && option.x1 <= trigger.x1);
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "This folder");
    tab_to(window, "Allow Provider · Studio");
    window.simulate_keystrokes("space");
    assert_eq!(project_image_text(window, "Effective"), "Effective · Off");
    assert_eq!(focus_name(window), "Allow Provider · Studio");
    window.simulate_keystrokes("space");
    assert!(project_image_text(window, "Effective").contains("Provider · Studio / illustrator"));
    window.simulate_keystrokes("shift-tab");
    assert_eq!(
        focus_name(window),
        "Allow Provider · OpenAI Images. Blocked by an enclosing folder"
    );
    tab_to(window, "This folder");
    window.simulate_keystrokes("enter");
    tab_to(window, "Provider · Studio / pencil");
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "This folder");
    assert_eq!(
        project_image_text(window, "Effective"),
        "Effective · Provider · Studio / pencil"
    );
    window.simulate_keystrokes("enter tab tab enter");
    assert_eq!(project_image_text(window, "Effective"), "Effective · Off");
    window.simulate_keystrokes("enter tab enter");
    assert!(project_image_text(window, "Effective").contains("Harness · Antigravity"));
    view.read_with(window, |v, _| {
        let policies = &v.providers.status.project_capabilities;
        assert_eq!(policies.len(), 1);
        assert_eq!(policies[0].folder, "/projects/tide");
    });
    window.simulate_keystrokes("escape");
    assert_eq!(focus_name(window), "Manage image generation");
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Folder");
    window.simulate_keystrokes("enter");
    tab_to(window, "Another folder…");
    window.simulate_keystrokes("enter");
    assert_eq!(focus_name(window), "Image folder path");
    window.simulate_input("/projects/tide/release/art");
    window.simulate_keystrokes("tab");
    assert_eq!(focus_name(window), "Browse for a folder");
    window.simulate_keystrokes("tab enter");
    assert_eq!(focus_name(window), "Folder");
    assert!(project_image_text(window, "Inherited").contains("/projects/tide"));
    window.simulate_keystrokes("tab enter");
    tab_to(window, "Harness · Antigravity");
    window.simulate_keystrokes("enter");
    assert_eq!(
        project_image_text(window, "Effective"),
        "Effective · Harness · Antigravity / gemini-4-neon"
    );
    view.read_with(window, |v, _| {
        assert_eq!(
            v.providers.status.project_capabilities[1].folder,
            "/projects/tide/release/art"
        );
    });
}

#[gpui::test]
fn external_navigation_switches_pages_selects_projects_and_guards_unsaved_drafts(cx: &mut TestAppContext) {
    use crate::state::PageId;
    use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};

    cx.update(crate::bind_settings_keys);
    let (view, window) = open("harnesses", cx);
    view.read_with(window, |v, _| assert_eq!(v.state.page, PageId::Harnesses));

    let reply = window.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://projects/proj-99".into()),
                },
                window,
                cx,
            )
        })
    });
    assert_eq!(
        reply,
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    );
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Projects);
        assert_eq!(v.projects.selected.as_deref(), Some("proj-99"));
    });

    let same_page_project = window.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://projects/proj-100".into()),
                },
                window,
                cx,
            )
        })
    });
    assert_eq!(
        same_page_project,
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    );
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Projects);
        assert_eq!(v.projects.selected.as_deref(), Some("proj-100"));
    });

    let to_harnesses = window.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://harnesses".into()),
                },
                window,
                cx,
            )
        })
    });
    assert_eq!(
        to_harnesses,
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    );

    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.state.draft.as_mut().unwrap().name = "Unsaved Edit".into();
            cx.notify();
        });
    });
    let blocked_harness = window.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://general".into()),
                },
                window,
                cx,
            )
        })
    });
    assert_eq!(
        blocked_harness,
        ControlReply::Ok {
            outcome: NavigateOutcome::BlockedByDraft,
        }
    );
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Harnesses);
        assert_eq!(v.state.draft.as_ref().unwrap().name, "Unsaved Edit");
    });
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert!(
        tree.find(Role::Status, "Save or discard your harness changes first.")
            .is_some()
    );
    assert_eq!(
        tree.find(Role::Button, "Save").unwrap().id,
        crowbar_ui::capture_window_tree(window).unwrap().focus
    );

    let disconnected = window.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.state.apply_disconnected("Disconnected".into());
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://general".into()),
                },
                w,
                cx,
            )
        })
    });
    assert_eq!(disconnected, blocked_harness);
    window.run_until_parked();
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Harnesses);
        assert_eq!(v.state.draft.as_ref().unwrap().name, "Unsaved Edit");
    });
    assert!(
        assert_window_tree(window)
            .find(Role::Status, "Reconnect to Lever to save your harness changes.")
            .is_some()
    );
    window.update(|w, _| w.remove_window());

    let (view, window) = open("providers-configured", cx);
    window.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.providers.draft.as_mut().unwrap().name = "Unsaved Provider".into();
            cx.notify();
        });
    });
    let blocked_provider = window.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.handle_external_navigation(
                ControlRequest::Navigate {
                    target: Some("crowbar-lever-settings://capabilities".into()),
                },
                window,
                cx,
            )
        })
    });
    assert_eq!(
        blocked_provider,
        ControlReply::Ok {
            outcome: NavigateOutcome::BlockedByDraft,
        }
    );
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Providers);
        assert_eq!(
            v.state.confirm,
            Some(crate::state::PendingConfirm::DiscardUnsavedProvider {
                target: crate::state::ProviderDestination::Page(PageId::Capabilities),
            })
        );
    });
}

#[gpui::test]
fn a_forwarded_project_survives_the_provider_discard_prompt(cx: &mut TestAppContext) {
    use crate::state::PageId;
    use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};

    cx.update(crate::bind_settings_keys);
    let (view, window) = open("providers-unsaved", cx);
    for (project, action) in [("first", "Keep editing"), ("second", "Discard edits")] {
        let reply = window.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some(format!("crowbar-lever-settings://projects/{project}")),
                    },
                    window,
                    cx,
                )
            })
        });
        assert_eq!(
            reply,
            ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft
            }
        );
        window.run_until_parked();
        view.read_with(window, |v, _| {
            assert_eq!(v.state.page, PageId::Providers);
            assert!(v.providers.draft_is_dirty());
            assert_ne!(v.projects.selected.as_deref(), Some(project));
        });
        click(window, Role::Button, action);
    }
    view.read_with(window, |v, _| {
        assert_eq!(v.state.page, PageId::Projects);
        assert_eq!(v.projects.selected.as_deref(), Some("second"));
        assert!(!v.providers.draft_is_dirty());
    });
}

#[gpui::test]
fn every_scene_draws_its_text_at_the_persons_size_and_keeps_its_controls_apart(cx: &mut TestAppContext) {
    use crate::state::PageId;
    use crowbar_ui::crowbar_theme::typography::TextSize;
    use crowbar_ui::{FONT_UI, TEXT_SUPPORTING};

    for scene in crate::gallery::SCENES {
        for (width, height) in [(800_f32, 640_f32), (980., 720.)] {
            for text in [11, 13, 20] {
                let size = TextSize::new(text).unwrap();
                let (view, window) = open(scene, cx);
                window.simulate_resize(gpui::size(px(width), px(height)));
                window.update(|_, cx| {
                    view.update(cx, |v, cx| {
                        v.palette = v.palette.with_text_size(size);
                        v.sync_input_palettes(cx);
                        cx.notify();
                    });
                });
                let tree = assert_window_tree(window);
                let scale = f64::from(window.update(|w, _| w.scale_factor()));
                let at = format!("{scene} at {width}x{height} and {text}px");
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                for control in tree.controls.iter().filter(|c| !c.hidden) {
                    if let Some(b) = control.bounds {
                        assert!(
                            b.x0 >= 0.
                                && b.x1 <= f64::from(width) * scale
                                && b.y0 >= 0.
                                && b.y1 <= f64::from(height) * scale,
                            "{at}: {} {b:?}",
                            control.name
                        );
                    }
                }
                let high = |role, name: &str| {
                    let control = tree.find(role, name).unwrap_or_else(|| panic!("{at}: {name}"));
                    control.bounds.unwrap_or_else(|| panic!("{at}: {name}")).height() / scale
                };
                for page in PageId::ALL {
                    assert_eq!(high(Role::Tab, page.label()), f64::from(size.grow(36.)), "{at}");
                }
                let title = tree.controls.iter().find(|c| c.role == Role::Heading).unwrap();
                assert_eq!(
                    title.bounds.unwrap().height() / scale,
                    f64::from(size.scale(32.)),
                    "{at}: {}",
                    title.name
                );
                if *scene == "harnesses" {
                    let add = tree.find(Role::Button, "Add harness").unwrap().bounds.unwrap();
                    assert_eq!(add.height() / scale, f64::from(size.grow(32.)), "{at}");
                    let label = window.update(|w, _| {
                        let mut face = gpui::font(FONT_UI);
                        face.weight = gpui::FontWeight::SEMIBOLD;
                        let run = gpui::TextRun {
                            len: "Add harness".len(),
                            font: face,
                            color: gpui::black(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let drawn = px(size.scale(TEXT_SUPPORTING));
                        w.text_system()
                            .shape_line("Add harness".into(), drawn, &[run], None)
                            .width
                    });
                    let expected = f64::from(f32::from(label)) + 2. * 12. + 2.;
                    assert!((add.width() / scale - expected).abs() <= 1., "{at}: {add:?} {expected}");
                }
                window.update(|w, _| w.remove_window());
            }
        }
    }
}

const INSTRUCTIONS: &str = "Instructions for Tide release";

fn instructions_status(window: &mut VisualTestContext) -> String {
    let tree = assert_window_tree(window);
    let status = [
        "Saved.",
        "Removed. History can bring them back.",
        "Restored.",
        "Unsaved changes",
    ]
    .into_iter()
    .chain([crate::state::instructions::CHANGED_ELSEWHERE])
    .find(|text| tree.find(Role::Status, text).is_some());
    status.unwrap_or_default().to_owned()
}

fn field_text(window: &mut VisualTestContext, name: &str) -> String {
    let tree = assert_window_tree(window);
    let field = tree.controls.iter().find(|control| control.name == name);
    field
        .unwrap_or_else(|| panic!("no {name} among {:?}", tree.controls))
        .value
        .clone()
        .unwrap_or_default()
}

fn saved_instructions(view: &Entity<LeverSettingsView>, window: &mut VisualTestContext) -> Option<String> {
    let request = AgentHomeRequest::Read {
        path: crate::state::instructions::project_file("release")?,
        at: None,
    };
    view.read_with(window, |view, _| match view.backend.agent_home(request) {
        Ok(AgentHomeReply::Read { text, .. }) => Some(text),
        _ => None,
    })
}

pub(super) fn press(window: &mut VisualTestContext, name: &str) {
    tab_to(window, name);
    window.simulate_keystrokes("enter");
    window.run_until_parked();
}

#[gpui::test]
fn a_project_starts_without_instructions_and_the_keyboard_can_write_remove_and_restore_them(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions-empty", cx);
    assert_eq!(field_text(window, INSTRUCTIONS), "");
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, "Save instructions").unwrap().disabled);
    assert!(tree.find(Role::Button, "Remove instructions").is_none());
    assert!(saved_instructions(&view, window).is_none());
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Name each file.");
    window.simulate_keystrokes("enter");
    window.simulate_input("Ask before a release.");
    assert_eq!(instructions_status(window), "Unsaved changes");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(instructions_status(window), "Saved.");
    let text = "Name each file.\nAsk before a release.";
    assert_eq!(saved_instructions(&view, window).unwrap(), text);
    assert_eq!(focus_name(window), INSTRUCTIONS);
    press(window, "Remove instructions");
    assert_eq!(instructions_status(window), "Removed. History can bring them back.");
    assert!(saved_instructions(&view, window).is_none());
    assert_eq!(field_text(window, INSTRUCTIONS), "");
    window.simulate_keystrokes("shift-tab");
    assert_eq!(focus_name(window), "History");
    window.simulate_keystrokes("enter");
    press(window, "Restore the version from 1 day ago");
    assert_eq!(instructions_status(window), "Restored.");
    assert_eq!(saved_instructions(&view, window).unwrap(), text);
    assert_eq!(field_text(window, INSTRUCTIONS), text);
}

#[test]
fn history_finds_a_removed_file_behind_any_number_of_other_saves() {
    use crate::backend::LeverBackend;
    use crate::state::instructions::{Act, Answer, Ask, project_file};
    use crowbar_protocol::lever::DefinitionChange;
    let (backend, _) = GalleryBackend::for_scene("project-instructions-empty");
    let saved = |request| match backend.agent_home(request).unwrap() {
        AgentHomeReply::Saved { revision, .. } => revision,
        other => panic!("{other:?}"),
    };
    let path = project_file("release").unwrap();
    let written = saved(AgentHomeRequest::Edit {
        path: path.clone(),
        expected: None,
        text: "Mine.".into(),
    });
    let removed = saved(AgentHomeRequest::Remove {
        path: path.clone(),
        expected: written.clone(),
    });
    let other = project_file("other").unwrap();
    let mut expected = None;
    for count in 0..12 {
        expected = Some(saved(AgentHomeRequest::Edit {
            path: other.clone(),
            expected,
            text: count.to_string(),
        }));
    }
    let versions = |project: &str, act| {
        let ask = Ask {
            project: project.into(),
            path: project_file(project).unwrap(),
            expected: None,
            act,
        };
        match ask.run(&backend).unwrap() {
            Answer::Loaded(loaded) => loaded.versions,
            Answer::Older(versions) => versions,
            Answer::Conflict(_) => panic!("nothing was written"),
        }
    };
    let mut found = versions("release", Act::Load);
    assert!(!found.list.is_empty());
    while let Some(before) = found.before.take() {
        let older = versions("release", Act::Older(before));
        found.list.extend(older.list);
        found.before = older.before;
    }
    let found: Vec<_> = found
        .list
        .into_iter()
        .map(|version| (version.revision, version.change))
        .collect();
    assert_eq!(
        found,
        [
            (removed, DefinitionChange::Removed),
            (written, DefinitionChange::Created)
        ]
    );
    let never = versions("never", Act::Load);
    assert!(never.list.is_empty() && never.before.is_none());
}

#[gpui::test]
fn a_change_made_elsewhere_keeps_the_persons_text_and_a_second_save_replaces_it(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions-empty", cx);
    let path = crate::state::instructions::project_file("release").unwrap();
    view.read_with(window, |view, _| {
        view.backend
            .agent_home(AgentHomeRequest::Edit {
                path,
                expected: None,
                text: "From elsewhere.".into(),
            })
            .unwrap()
    });
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Mine.");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(
        instructions_status(window),
        crate::state::instructions::CHANGED_ELSEWHERE
    );
    assert_eq!(field_text(window, INSTRUCTIONS), "Mine.");
    assert_eq!(saved_instructions(&view, window).unwrap(), "From elsewhere.");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(saved_instructions(&view, window).unwrap(), "Mine.");
    tab_to(window, INSTRUCTIONS);
    window.simulate_input(" More.");
    press(window, "Discard");
    assert_eq!(field_text(window, INSTRUCTIONS), "Mine.");
}

#[gpui::test]
fn what_else_applies_names_its_source_and_opens_it_without_losing_unsaved_text(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let state = state_for_scene("project-instructions").unwrap();
    let (backend, providers) = GalleryBackend::for_scene("project-instructions");
    let backend = Arc::new(backend);
    let shared = Arc::clone(&backend);
    let (view, window) = cx.add_window_view(|w, cx| {
        let view = LeverSettingsView::new(state, providers, shared, None, None, w, cx);
        crate::gallery_view(view, w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    window.run_until_parked();
    let folder = &crate::gallery::sample_project().primary;
    let rows = view.read_with(window, |view, _| {
        let mut guidance = view.backend.project_guidance("release").unwrap();
        guidance.harnesses[1]
            .repository
            .push(crowbar_protocol::lever::RepositoryGuidance {
                path: "/home/CLAUDE.md".into(),
                read_by_harness: true,
            });
        let own = crate::state::instructions::project_file("release").unwrap();
        crate::state::instructions::sources(&guidance, folder, &own, [])
            .into_iter()
            .map(|source| (source.title, source.detail))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        rows,
        [
            (
                "Every project".into(),
                "global/instructions/style.md · A more specific file with this name replaces it for Codex".into()
            ),
            ("Only Codex".into(), "harness/codex/instructions/style.md".into()),
            (
                "Skill · This project".into(),
                "project/release/skills/check/SKILL.md".into()
            ),
            (
                "AGENTS.md".into(),
                "Found in the folder · OpenCode and Codex read it themselves".into()
            ),
            (
                "/home/CLAUDE.md".into(),
                "Found in a folder above · Codex reads it itself".into()
            ),
        ]
    );
    let original = field_text(window, INSTRUCTIONS);
    tab_to(window, INSTRUCTIONS);
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Unsaved words.");
    press(window, "Open global/instructions/style.md");
    let other = "Instructions in global/instructions/style.md";
    assert_eq!(focus_name(window), other);
    assert_eq!(
        field_text(window, other),
        "Write short sentences. Say what you checked."
    );
    let closes = window.update(|_, cx| view.update(cx, |view, cx| view.request_close(cx)));
    assert!(!closes);
    window.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    assert!(
        assert_window_tree(window)
            .find(Role::Status, "You have unsaved instruction edits.")
            .is_some()
    );
    window.simulate_keystrokes("escape");
    press(window, "Back to this project");
    assert_eq!(field_text(window, INSTRUCTIONS), "Unsaved words.");
    assert_eq!(saved_instructions(&view, window).unwrap(), original);
    press(window, "Open project/release/skills/check/SKILL.md");
    let skill = "Skill in project/release/skills/check/SKILL.md";
    assert_eq!(focus_name(window), skill);
    let text = field_text(window, skill);
    assert!(text.contains("description: Check release notes."));
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input(&text.replace("its ticket", "the issue"));
    press(window, "Save skill");
    assert_eq!(instructions_status(window), "Saved.");
    press(window, "Back to this project");
    assert_eq!(field_text(window, INSTRUCTIONS), "Unsaved words.");
    press(window, "Open project/release/skills/check/SKILL.md");
    assert!(field_text(window, skill).contains("the issue"));
    press(window, "Remove skill");
    assert!(field_text(window, skill).is_empty());
    press(window, "Back to this project");
    assert_eq!(field_text(window, INSTRUCTIONS), "Unsaved words.");
    press(window, "Open AGENTS.md in Editor");
    assert_eq!(*backend.opened.lock().unwrap(), [format!("{folder}/AGENTS.md")]);
}

#[gpui::test]
fn a_replacement_draft_for_a_removed_skill_can_be_reopened_saved_or_discarded(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let action = "Open project/release/skills/check/SKILL.md";
    let field = "Skill in project/release/skills/check/SKILL.md";
    press(window, action);
    let text = field_text(window, field).replace("its ticket", "the issue");
    for save in [true, false] {
        press(window, "Remove skill");
        assert!(field_text(window, field).is_empty());
        window.simulate_input(&text);
        press(window, "Back to this project");
        assert!(assert_window_tree(window).find(Role::Button, action).is_some());
        press(window, action);
        assert_eq!(field_text(window, field), text);
        if save {
            press(window, "Save skill");
            assert_eq!(instructions_status(window), "Saved.");
            press(window, "Back to this project");
            press(window, action);
            assert_eq!(field_text(window, field), text);
        } else {
            press(window, "Discard");
            press(window, "Back to this project");
            assert!(assert_window_tree(window).find(Role::Button, action).is_none());
        }
    }
    assert!(window.update(|_, cx| view.update(cx, |view, cx| view.request_close(cx))));
}

#[gpui::test]
fn an_unreadable_saved_skill_never_hides_its_unsaved_draft(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::DefinitionPath;

    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    let path = DefinitionPath::try_from("project/release/skills/check/SKILL.md".to_owned()).unwrap();
    let field = format!("Skill in {path}");
    let draft = format!("Open draft for {path}");
    let read = || AgentHomeRequest::Read {
        path: path.clone(),
        at: None,
    };
    tab_to(window, INSTRUCTIONS);
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Keep these project edits.");
    press(window, &format!("Open {path}"));
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Only in my draft.");
    view.read_with(window, |view, _| {
        let AgentHomeReply::Read { revision, .. } = view.backend.agent_home(read()).unwrap() else {
            panic!()
        };
        view.backend
            .agent_home(AgentHomeRequest::Edit {
                path: path.clone(),
                expected: Some(revision),
                text: "Malformed saved version.".into(),
            })
            .unwrap();
        assert!(view.backend.agent_home(read()).is_err());
    });
    press(window, "Back to this project");
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, &format!("Open {path}")).is_none());
    assert!(tree.find(Role::Button, &draft).is_some());
    press(window, &draft);
    assert_eq!(focus_name(window), field);
    assert_eq!(field_text(window, &field), "Only in my draft.");
    let warning = "Lever couldn’t read the saved skill. You can copy or discard this draft.";
    assert!(assert_window_tree(window).find(Role::Status, warning).is_some());
    window.simulate_keystrokes("ctrl-a ctrl-c backspace ctrl-s");
    window.run_until_parked();
    let copied = window.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("Only in my draft."));
    assert_eq!(field_text(window, &field), "Only in my draft.");
    assert!(view.read_with(window, |view, _| view.backend.agent_home(read()).is_err()));
    let tree = assert_window_tree(window);
    assert!(tree.find(Role::Button, "Save skill").is_none());
    assert!(tree.find(Role::Button, "Remove skill").is_none());
    assert!(tree.find(Role::Button, "History").unwrap().disabled);
    press(window, "Back to this project");
    press(window, &draft);
    assert_eq!(field_text(window, &field), "Only in my draft.");
    press(window, "Discard");
    assert!(assert_window_tree(window).find(Role::Button, &draft).is_none());
    assert_eq!(focus_name(window), INSTRUCTIONS);
    assert_eq!(field_text(window, INSTRUCTIONS), "Keep these project edits.");
    press(window, "Discard");
    assert!(window.update(|_, cx| view.update(cx, |view, cx| view.request_close(cx))));
}

#[gpui::test]
fn closing_names_each_unsaved_skill_role_and_team_without_mixing_their_drafts(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    press(window, "Open project/release/skills/check/SKILL.md");
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("Keep the skill draft.");
    press(window, "Threads");
    press(window, "Manage roles");
    window.simulate_input("check");
    press(window, "Open or create");
    window.simulate_input("Keep the role draft.");
    press(window, "Back to roles");
    press(window, "Manage teams");
    window.simulate_input("check");
    press(window, "Open or create");
    window.simulate_input(r#"{"members":[{"role":"check"}]}"#);
    assert!(!window.update(|_, cx| view.update(cx, |view, cx| view.request_close(cx))));
    window.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    let notice = "You have unsaved skill, role and team edits.";
    assert!(assert_window_tree(window).find(Role::Status, notice).is_some());
    window.simulate_keystrokes("escape");
    assert!(field_text(window, "Team in global/teams/check.json").contains("members"));
    press(window, "Back to teams");
    press(window, "Manage roles");
    press(window, "Edit global/roles/check.md");
    assert_eq!(
        field_text(window, "Role in global/roles/check.md"),
        "Keep the role draft."
    );
    press(window, "Projects");
    assert_eq!(
        field_text(window, "Skill in project/release/skills/check/SKILL.md"),
        "Keep the skill draft."
    );
}

#[test]
fn the_project_skill_list_stays_separate_from_saved_roles_and_teams() {
    use crate::backend::LeverBackend;
    use crowbar_protocol::lever::DefinitionPath;

    let (backend, _) = GalleryBackend::for_scene("project-instructions");
    let sources = || {
        backend
            .project_guidance("release")
            .unwrap()
            .harnesses
            .into_iter()
            .map(|harness| harness.instructions.sources)
            .collect::<Vec<_>>()
    };
    let before = sources();
    assert!(
        before
            .iter()
            .flatten()
            .any(|source| source.path.to_string() == "project/release/skills/check/SKILL.md")
    );
    for (file, text) in [
        ("project/release/roles/check.md", "Check every footnote."),
        ("project/release/teams/check.json", r#"{"members":[{"role":"check"}]}"#),
    ] {
        let reply = backend.agent_home(AgentHomeRequest::Edit {
            path: DefinitionPath::try_from(file.to_owned()).unwrap(),
            expected: None,
            text: text.into(),
        });
        assert!(matches!(reply, Ok(AgentHomeReply::Saved { .. })));
    }
    assert_eq!(sources(), before);
}

#[test]
fn a_skill_draft_appears_once_and_only_in_its_project() {
    use crate::backend::LeverBackend;
    use crate::state::instructions::{Opens, project_file, sources};
    use crowbar_protocol::lever::DefinitionPath;

    let (backend, _) = GalleryBackend::for_scene("project-instructions");
    let guidance = backend.project_guidance("release").unwrap();
    let skill = |project, name| DefinitionPath::try_from(format!("project/{project}/skills/{name}/SKILL.md")).unwrap();
    let saved = skill("release", "check");
    let removed = skill("release", "removed");
    let elsewhere = skill("book", "check");
    let folder = &crate::gallery::sample_project().primary;
    let rows = sources(
        &guidance,
        folder,
        &project_file("release").unwrap(),
        [&saved, &removed, &elsewhere],
    );
    let listed = |path: &DefinitionPath| {
        rows.iter()
            .filter(|row| row.opens == Some(Opens::Definition(path.clone())))
            .map(|row| row.detail.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&saved), [saved.to_string()]);
    assert_eq!(listed(&removed), [format!("{removed} · Unsaved draft")]);
    assert!(listed(&elsewhere).is_empty());
}

#[test]
fn an_invalid_skill_explains_recovery_without_offering_to_open_unreadable_text() {
    use crate::backend::LeverBackend;
    use crate::state::instructions::{project_file, sources};
    use crowbar_protocol::lever::{DefinitionKind, InstructionState};

    let (backend, _) = GalleryBackend::for_scene("project-instructions");
    let mut guidance = backend.project_guidance("release").unwrap();
    for harness in &mut guidance.harnesses {
        for source in &mut harness.instructions.sources {
            if source.path.kind() == DefinitionKind::Skill {
                source.state = InstructionState::Invalid;
            }
        }
    }
    let folder = &crate::gallery::sample_project().primary;
    let rows = sources(&guidance, folder, &project_file("release").unwrap(), []);
    let skill = rows.iter().find(|row| row.title == "Skill · This project").unwrap();
    assert!(skill.opens.is_none());
    assert!(skill.detail.contains("crowbar-agent home history"));
    assert!(skill.detail.contains("recover"));
}

fn change_elsewhere(
    view: &Entity<LeverSettingsView>,
    window: &mut VisualTestContext,
    text: &str,
) -> Option<AgentHomeReply> {
    let path = crate::state::instructions::project_file("release")?;
    view.read_with(window, |view, _| {
        let expected = match view.backend.agent_home(AgentHomeRequest::Read {
            path: path.clone(),
            at: None,
        }) {
            Ok(AgentHomeReply::Read { revision, .. }) => Some(revision),
            _ => None,
        };
        view.backend
            .agent_home(AgentHomeRequest::Edit {
                path,
                expected,
                text: text.into(),
            })
            .ok()
    })
}

#[gpui::test]
fn removing_or_restoring_over_a_newer_version_shows_it_and_changes_nothing(cx: &mut TestAppContext) {
    use crate::state::instructions::NEWER_SHOWN;
    cx.update(crate::bind_settings_keys);
    for act in ["Remove", "Restore", "Save nothing"] {
        let (view, window) = open("project-instructions", cx);
        press(window, "History");
        assert!(change_elsewhere(&view, window, "Newer.").is_some());
        if act == "Save nothing" {
            tab_to(window, INSTRUCTIONS);
            window.simulate_keystrokes("ctrl-a backspace ctrl-s");
            window.run_until_parked();
        } else {
            let tree = assert_window_tree(window);
            let named = tree.controls.iter().find(|control| control.name.starts_with(act));
            press(window, &named.unwrap().name.clone());
        }
        assert!(
            assert_window_tree(window).find(Role::Status, NEWER_SHOWN).is_some(),
            "{act}"
        );
        assert_eq!(field_text(window, INSTRUCTIONS), "Newer.", "{act}");
        window.simulate_keystrokes("ctrl-s");
        window.run_until_parked();
        assert_eq!(saved_instructions(&view, window).unwrap(), "Newer.", "{act}");
    }
}

#[gpui::test]
fn a_warning_about_a_newer_version_stays_with_the_unsaved_text_until_it_is_settled(cx: &mut TestAppContext) {
    use crate::state::instructions::CHANGED_ELSEWHERE;
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("project-instructions", cx);
    assert!(change_elsewhere(&view, window, "Newer.").is_some());
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Mine. ");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(instructions_status(window), CHANGED_ELSEWHERE);
    let mine = field_text(window, INSTRUCTIONS);
    press(window, "Open global/instructions/style.md");
    assert_eq!(instructions_status(window), "");
    press(window, "Back to this project");
    assert_eq!(field_text(window, INSTRUCTIONS), mine);
    assert_eq!(instructions_status(window), CHANGED_ELSEWHERE);
    press(window, "History");
    assert_eq!(instructions_status(window), CHANGED_ELSEWHERE);
    assert!(change_elsewhere(&view, window, "Newest.").is_some());
    tab_to(window, INSTRUCTIONS);
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(instructions_status(window), CHANGED_ELSEWHERE);
    assert_eq!(saved_instructions(&view, window).unwrap(), "Newest.");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(instructions_status(window), "Saved.");
    assert_eq!(saved_instructions(&view, window).unwrap(), mine);
}

#[gpui::test]
fn turning_a_harness_on_or_off_checks_what_else_applies_and_leaves_unsaved_text_alone(cx: &mut TestAppContext) {
    use crate::backend::LiveEvent;
    use crowbar_protocol::lever::DefinitionPath;
    cx.update(crate::bind_settings_keys);
    let state = state_for_scene("project-instructions").unwrap();
    let (backend, providers) = GalleryBackend::for_scene("project-instructions");
    let (tx, rx) = async_channel::unbounded();
    let (view, window) = cx.add_window_view(|w, cx| {
        let view = LeverSettingsView::new(state, providers, Arc::new(backend), Some(rx), None, w, cx);
        crate::gallery_view(view, w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    window.run_until_parked();
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Mine. ");
    let mine = field_text(window, INSTRUCTIONS);
    let path = DefinitionPath::try_from("global/instructions/order.md".to_owned()).unwrap();
    view.read_with(window, |view, _| {
        let edit = AgentHomeRequest::Edit {
            path,
            expected: None,
            text: "Order.".into(),
        };
        view.backend.agent_home(edit).unwrap()
    });
    let listed = |window: &mut VisualTestContext| {
        assert_window_tree(window)
            .find(Role::Button, "Open global/instructions/order.md")
            .is_some()
    };
    for (enabled, expected) in [(true, false), (false, true)] {
        let mut snapshot = view.read_with(window, |view, _| view.state.snapshot().clone());
        snapshot.instances[0].config.enabled = enabled;
        tx.try_send(LiveEvent::Instances(Box::new(snapshot))).unwrap();
        tx.try_send(LiveEvent::Projects(Ok(vec![crate::gallery::sample_project()])))
            .unwrap();
        window.run_until_parked();
        assert_eq!(listed(window), expected, "{enabled}");
        assert_eq!(field_text(window, INSTRUCTIONS), mine);
        assert_eq!(focus_name(window), INSTRUCTIONS);
    }
}

#[gpui::test]
fn a_harness_changed_in_this_window_is_followed_when_the_person_returns_to_the_project(cx: &mut TestAppContext) {
    use crate::backend::LiveEvent;
    use crate::state::{AddHarnessWizard, LeverSettingsState, PendingConfirm};
    use crowbar_protocol::lever::DefinitionPath;
    cx.update(crate::bind_settings_keys);
    let state = state_for_scene("project-instructions").unwrap();
    let (backend, providers) = GalleryBackend::for_scene("project-instructions");
    let (tx, rx) = async_channel::unbounded();
    let (view, window) = cx.add_window_view(|w, cx| {
        let view = LeverSettingsView::new(state, providers, Arc::new(backend), Some(rx), None, w, cx);
        crate::gallery_view(view, w, cx)
    });
    window.simulate_resize(size(px(800.), px(640.)));
    window.run_until_parked();
    tab_to(window, INSTRUCTIONS);
    window.simulate_input("Mine. ");
    let mine = field_text(window, INSTRUCTIONS);

    type Change = fn(&mut LeverSettingsState, &GalleryBackend) -> bool;
    let changes: [(&str, Option<Change>); 6] = [
        ("switched", None),
        (
            "renamed",
            Some(|state, backend| {
                state.select_instance_local("opencode-work");
                state.draft.as_mut().unwrap().name = "Office".into();
                state.save_draft(backend)
            }),
        ),
        (
            "reset",
            Some(|state, backend| {
                state.confirm = Some(PendingConfirm::ResetInstance {
                    id: "opencode".into(),
                    name: "OpenCode".into(),
                });
                state.execute_confirm(backend)
            }),
        ),
        (
            "added",
            Some(|state, backend| {
                let mut wizard = AddHarnessWizard::new();
                wizard.set_name("Second".into());
                state.add_wizard = Some(wizard);
                state.finish_add_wizard(backend)
            }),
        ),
        (
            "removed",
            Some(|state, backend| {
                state.confirm = Some(PendingConfirm::RemoveInstance {
                    id: "opencode-work".into(),
                    name: "Office".into(),
                });
                state.execute_confirm(backend)
            }),
        ),
        (
            "replaced",
            Some(|state, backend| {
                state.confirm = Some(PendingConfirm::RemoveInstance {
                    id: "second".into(),
                    name: "Second".into(),
                });
                let mut wizard = AddHarnessWizard::new();
                wizard.select_kind(crowbar_protocol::lever::HarnessKind::ALL[1]);
                wizard.set_name("Second".into());
                state.execute_confirm(backend) && {
                    state.add_wizard = Some(wizard);
                    state.finish_add_wizard(backend)
                }
            }),
        ),
    ];
    let (gallery, _) = GalleryBackend::for_scene("project-instructions");
    for (name, change) in changes {
        let path = format!("global/instructions/{name}.md");
        let row = format!("Open {path}");
        view.read_with(window, |view, _| {
            let edit = AgentHomeRequest::Edit {
                path: DefinitionPath::try_from(path).unwrap(),
                expected: None,
                text: "Order.".into(),
            };
            view.backend.agent_home(edit).unwrap()
        });
        click(window, Role::Tab, "Harnesses");
        click(window, Role::Tab, "Projects");
        assert!(
            assert_window_tree(window).find(Role::Button, &row).is_none(),
            "{name}: unchanged harnesses need no new list"
        );
        click(window, Role::Tab, "Harnesses");
        match change {
            None => click(window, Role::Switch, "Enable OpenCode"),
            Some(change) => view.update(window, |view, cx| {
                assert!(change(&mut view.state, &gallery), "{name}");
                cx.notify();
            }),
        }
        let snapshot = view.read_with(window, |view, _| view.state.snapshot().clone());
        tx.try_send(LiveEvent::Instances(Box::new(snapshot))).unwrap();
        tx.try_send(LiveEvent::Projects(Ok(vec![crate::gallery::sample_project()])))
            .unwrap();
        window.run_until_parked();
        click(window, Role::Tab, "Projects");
        assert!(
            assert_window_tree(window).find(Role::Button, &row).is_some(),
            "{name}: the list was not read again"
        );
        assert_eq!(field_text(window, INSTRUCTIONS), mine);
    }
}

#[gpui::test]
fn codex_access_can_be_changed_by_keyboard_beside_levers_own_choice(cx: &mut TestAppContext) {
    use crowbar_protocol::lever::AccessChoice;
    use crowbar_ui::crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    cx.update(crate::bind_settings_keys);
    for theme in [nullkeel_dark(), nullkeel_light()] {
        let (view, window) = open("codex-access", cx);
        window.simulate_resize(size(px(720.), px(600.)));
        window.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.palette = crowbar_ui::UiPalette::from_theme(&theme);
                v.sync_input_palettes(cx);
                let mut snapshot = v.state.snapshot().clone();
                snapshot.new_thread.instance = Some("codex".into());
                snapshot.new_thread.mode = Some(AccessChoice::Auto.mode().id());
                v.state.apply_snapshot(snapshot);
                cx.notify();
            });
        });
        window.run_until_parked();
        assert_window_tree(window).assert_visible(
            Role::Status,
            "Also affects Codex in the terminal. The mode in Threads takes priority in Lever.",
        );
        assert_window_tree(window).assert_visible(
            Role::Status,
            "Codex defaults to Ask first. Folder trust can change access.",
        );
        for (current, next) in [
            ("Ask first", "Ask first"),
            ("Ask first", "Full access"),
            ("Full access", "Ask first"),
            ("Ask first", "Auto"),
        ] {
            tab_to(window, "Codex access");
            window.simulate_keystrokes("enter");
            let tree = assert_window_tree(window);
            assert_eq!(tree.assert_visible(Role::ListBoxOption, current).selected, Some(true));
            tab_to(window, next);
            window.simulate_keystrokes("enter");
            assert_eq!(focus_name(window), "Codex access");
            tab_to(window, "Save access");
            window.simulate_keystrokes("enter");
            window.run_until_parked();
            let tree = assert_window_tree(window);
            tree.assert_visible(Role::Status, &format!("Saved {next} in config.toml."));
            assert_eq!(
                tree.assert_visible(Role::ComboBox, "Codex access").value.as_deref(),
                Some(next)
            );
            assert_eq!(
                view.read_with(window, |v, _| v.state.snapshot().new_thread.mode.clone()),
                Some(AccessChoice::Auto.mode().id())
            );
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn the_keyboard_edits_a_scoped_role_without_losing_a_draft_or_replacing_a_personal_file(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    press(window, "Manage roles");
    assert_eq!(focus_name(window), "Role name or scoped path");
    let file = "project/release/roles/reviewer.md";
    window.simulate_input(file);
    press(window, "Open or create");
    let field = format!("Role in {file}");
    assert_eq!(focus_name(window), field);
    window.simulate_input("Check references.");
    press(window, "Back to roles");
    press(window, &format!("Edit {file}"));
    assert_eq!(field_text(window, &field), "Check references.");
    let path = crowbar_protocol::lever::DefinitionPath::try_from(file.to_owned()).unwrap();
    let request = |window: &mut VisualTestContext, request| {
        view.read_with(window, |view, _| view.backend.agent_home(request).unwrap())
    };
    request(
        window,
        AgentHomeRequest::Edit {
            path: path.clone(),
            expected: None,
            text: "Personal.".into(),
        },
    );
    let saved = |window: &mut VisualTestContext| {
        let AgentHomeReply::Read { text, .. } = request(
            window,
            AgentHomeRequest::Read {
                path: path.clone(),
                at: None,
            },
        ) else {
            panic!()
        };
        text
    };
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(saved(window), "Personal.");
    assert_eq!(field_text(window, &field), "Check references.");
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(saved(window), "Check references.");
    press(window, "History");
    press(window, "Restore the version from 1 day ago");
    assert_eq!(saved(window), "Personal.");
}

#[gpui::test]
fn a_team_can_be_revised_explicitly_and_its_earlier_members_restored(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    let (view, window) = open("threads", cx);
    press(window, "Manage teams");
    assert_eq!(focus_name(window), "Team name or scoped path");
    let file = "global/teams/second-look.json";
    let field = format!("Team in {file}");
    let edit = format!("Edit {file}");
    press(window, &edit);
    assert_eq!(focus_name(window), field);
    let example = field_text(window, &field);
    assert!(example.contains("researcher") && example.contains("reviewer"));
    press(window, "Save team");
    press(window, "Back to teams");
    press(window, &edit);
    window.simulate_keystrokes("ctrl-a");
    let revision = r#"{"members":[{"role":"reviewer"},{"role":"tester"}]}"#;
    window.simulate_input(revision);
    press(window, "Back to teams");
    press(window, "Manage roles");
    press(window, "Manage teams");
    press(window, &edit);
    assert_eq!(field_text(window, &field), revision);
    let path = crowbar_protocol::lever::DefinitionPath::try_from(file.to_owned()).unwrap();
    let saved = |window: &mut VisualTestContext| {
        let AgentHomeReply::Read { text, .. } = view.read_with(window, |view, _| {
            view.backend
                .agent_home(AgentHomeRequest::Read {
                    path: path.clone(),
                    at: None,
                })
                .unwrap()
        }) else {
            panic!()
        };
        text
    };
    assert_eq!(saved(window), example);
    window.simulate_keystrokes("ctrl-s");
    window.run_until_parked();
    assert_eq!(saved(window), revision);
    window.simulate_keystrokes("ctrl-a backspace ctrl-s");
    window.run_until_parked();
    assert_eq!(field_text(window, &field), "");
    assert_eq!(saved(window), revision);
    press(window, "Discard");
    assert_eq!(field_text(window, &field), revision);
    press(window, "History");
    press(window, "Restore the version from 1 day ago");
    assert_eq!(saved(window), example);
}
