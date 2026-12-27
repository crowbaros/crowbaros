// SPDX-License-Identifier: MIT

use super::{app_entry, opened, test_model};
use crate::{
    compositor::{CompositorClient, RootState, test_support::scripted},
    events::Event,
    launcher::{
        Command, ItemKind, Launcher,
        items::{LauncherItem, entries},
        refresh_entries,
        search::{Query, ranked},
    },
    launcher_client::LauncherClient,
    quick_status::{OutputScale, QuickStatus},
};
use crowbar_actions::power::PowerAct;
use crowbar_protocol::launcher::{LauncherUsage, usage_token};
use gpui::{Role, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{
    os::unix::net::{UnixListener, UnixStream},
    sync::Arc,
};

pub(super) fn query(win: &mut VisualTestContext, text: &str) {
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input(text);
    win.run_until_parked();
}

pub(super) fn devices(on: bool) -> QuickStatus {
    let mut status = QuickStatus::default();
    status.wifi.available = true;
    status.wifi.powered = on;
    status.bluetooth.available = true;
    status.bluetooth.powered = on;
    status.transfer.available = true;
    status.transfer.discoverable = on;
    status.audio.available = true;
    status.audio.mic_available = true;
    status.audio.volume = 65;
    status.audio.muted = !on;
    status.audio.mic_muted = !on;
    status.display_scale.outputs.push(OutputScale {
        name: "DP-1".into(),
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        scale_120: 120,
    });
    status
}

fn requests(cx: &mut TestAppContext, response: Value, run: impl FnOnce(&mut VisualTestContext)) -> Vec<Value> {
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    let (model, _, mut win) = opened(cx);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let server = UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let Ok(line) = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES) else {
                break;
            };
            seen.push(serde_json::from_slice(&line).unwrap());
            write_json_line(&mut stream, &response).unwrap();
        }
        seen
    });
    model.update(cx, |m, _| {
        m.launcher_client = LauncherClient::with_socket(socket.clone());
        m.quick_status = devices(true);
    });
    cx.update(|cx| refresh_entries(&model, cx));
    run(&mut win);
    win.run_until_parked();
    drop(UnixStream::connect(socket).unwrap());
    peer.join().unwrap()
}

#[gpui::test]
fn destructive_power_requires_a_fresh_second_press_even_with_yolo(cx: &mut TestAppContext) {
    for (text, action) in [("restart", "reboot"), (">shutdown", "poweroff")] {
        let seen = requests(cx, json!({"ok":true}), |win| {
            win.update(|w, cx| {
                let model = w.root::<Launcher>().unwrap().unwrap().read(cx).model.clone();
                crate::handle_events(
                    &model,
                    vec![Event::RootState(RootState {
                        yolo: true,
                        until: None,
                        allowances: Vec::new(),
                    })],
                    cx,
                );
            });
            query(win, text);
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            assert!(win.update(|w, cx| {
                let view = w.root::<Launcher>().unwrap().unwrap();
                view.read(cx).model.read(cx).agent.state().yolo_mode()
                    && view.read(cx).confirming.is_some()
                    && w.is_layer_mapped()
            }));
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            assert!(!win.update(|w, _| w.is_layer_mapped()));
        });
        assert_eq!(seen, [json!({"op":"power","action":action})]);
    }
    let sleep = requests(cx, json!({"ok":true}), |win| {
        query(win, "suspend");
        win.simulate_keystrokes("enter");
    });
    assert_eq!(sleep, [json!({"op":"power","action":"suspend"})]);
}

#[gpui::test]
fn escape_edits_movement_menu_and_held_enter_never_send_a_power_request(cx: &mut TestAppContext) {
    let seen = requests(cx, json!({"ok":true}), |win| {
        for (text, act) in [("restart", PowerAct::Restart), ("shut down", PowerAct::Off)] {
            query(win, text);
            let pending = |win: &mut VisualTestContext| {
                win.update(|w, cx| w.root::<Launcher>().unwrap().unwrap().read(cx).confirming)
            };
            for cancel in [
                "escape",
                "down",
                "ctrl-p",
                "pageup",
                "pagedown",
                "backspace",
                "tab escape",
            ] {
                query(win, text);
                win.simulate_keystrokes("enter");
                assert_eq!(pending(win), Some(act));
                win.simulate_event(gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("enter").unwrap(),
                    is_held: true,
                    prefer_character_input: false,
                });
                assert_eq!(pending(win), Some(act));
                win.simulate_keystrokes(cancel);
                win.run_until_parked();
                assert_eq!(pending(win), None, "{text} {cancel}");
                assert!(win.update(|w, _| w.is_layer_mapped()));
            }
            query(win, text);
            win.simulate_keystrokes("tab enter");
            assert_eq!(pending(win), Some(act));
            win.simulate_keystrokes("escape");
        }
    });
    assert!(seen.is_empty(), "{seen:?}");
}

#[gpui::test]
fn a_double_click_cannot_confirm_power_and_losing_focus_cancels_it(cx: &mut TestAppContext) {
    for (text, name, act) in [
        ("restart", "Restart", PowerAct::Restart),
        ("shutdown", "Shut Down", PowerAct::Off),
    ] {
        for lose_focus in [false, true] {
            let seen = requests(cx, json!({"ok":true}), |win| {
                win.update(|w, _| w.activate_window());
                query(win, text);
                let at = super::control_center(win, Role::ListBoxOption, name);
                win.simulate_click(at, Default::default());
                win.run_until_parked();
                super::second_click(win, at);
                let pending = |win: &mut VisualTestContext| {
                    win.update(|w, cx| w.root::<Launcher>().unwrap().unwrap().read(cx).confirming)
                };
                assert_eq!(pending(win), Some(act));
                if lose_focus {
                    win.deactivate_window();
                    assert_eq!(pending(win), None);
                } else {
                    win.simulate_keystrokes("enter");
                }
            });
            if lose_focus {
                assert!(seen.is_empty(), "{seen:?}");
            } else {
                assert_eq!(
                    seen,
                    [json!({"op":"power","action":crowbar_protocol::launcher::power_word(act)})]
                );
            }
        }
    }
}

#[gpui::test]
fn moving_to_another_command_by_pointer_or_wheel_cancels_the_power_question(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point};
    for act in [PowerAct::Restart, PowerAct::Off] {
        for wheel in [true, false] {
            let seen = requests(cx, json!({"ok":true}), |win| {
                query(win, ">");
                let index = win.update(|w, cx| {
                    let view = w.root::<Launcher>().unwrap().unwrap();
                    let v = view.read(cx);
                    v.matches
                        .iter()
                        .position(|hit| v.items[hit.index].kind == ItemKind::Command(Command::Power(act)))
                        .unwrap()
                });
                for _ in 0..index {
                    win.simulate_keystrokes("down");
                }
                win.simulate_keystrokes("enter");
                win.run_until_parked();
                let (selected, other, delta) = win.update(|w, cx| {
                    let view = w.root::<Launcher>().unwrap().unwrap();
                    let v = view.read(cx);
                    assert_eq!(v.confirming, Some(act));
                    let other = v.offset() + usize::from(v.selected == v.offset());
                    (
                        format!("{} now?", v.selected_item().unwrap().title),
                        v.items[v.matches[other].index].title.clone(),
                        if v.offset() == 0 { -1. } else { 1. },
                    )
                });
                if wheel {
                    let position = super::control_center(win, Role::ListBoxOption, &selected);
                    win.simulate_event(ScrollEvent {
                        position,
                        delta: ScrollDelta::Lines(point(0., delta)),
                        ..Default::default()
                    });
                } else {
                    super::control_center(win, Role::ListBoxOption, &other);
                }
                win.run_until_parked();
                win.update(|w, cx| {
                    let view = w.root::<Launcher>().unwrap().unwrap();
                    let v = view.read(cx);
                    assert!(v.confirming.is_none());
                    assert_ne!(v.selected, index);
                    assert!(w.is_layer_mapped());
                });
            });
            assert!(seen.is_empty(), "{seen:?}");
        }
    }
}

#[gpui::test]
fn commands_respect_device_presence_and_keep_broad_settings_searches_visible(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    for text in [">wifi", ">bluetooth", ">volume", ">mic", ">localsend", ">dpi"] {
        query(&mut win, text);
        assert!(handle.read_with(cx, |v, _| v.matches.is_empty()).unwrap(), "{text}");
    }
    for on in [true, false] {
        model.update(cx, |m, _| m.quick_status = devices(on));
        cx.update(|cx| {
            crate::handle_events(
                &model,
                vec![Event::RootState(RootState {
                    yolo: on,
                    until: None,
                    allowances: Vec::new(),
                })],
                cx,
            );
        });
        for (text, command, state) in [
            ("wifi off", Command::Wifi(on), if on { "on" } else { "off" }),
            ("turn on wireless", Command::Wifi(on), if on { "on" } else { "off" }),
            (">bt", Command::Bluetooth(on), if on { "on" } else { "off" }),
            ("mute", Command::Volume(!on), "65%"),
            ("mute mic", Command::Microphone(!on), if on { "on" } else { "muted" }),
            ("turn mic on", Command::Microphone(!on), if on { "on" } else { "muted" }),
            (
                "microphone off",
                Command::Microphone(!on),
                if on { "on" } else { "muted" },
            ),
            ("turn off volume", Command::Volume(!on), "65%"),
            (
                "localsend",
                Command::Transfer(on),
                if on { "Discoverable" } else { "Hidden" },
            ),
            ("shield", Command::Yolo(on), if on { "Active" } else { "Off" }),
            ("lock", Command::Lock, "password"),
            ("lock screen", Command::Lock, "password"),
            ("screensaver", Command::Screensaver, "Fjord"),
            ("screen saver", Command::Screensaver, "Fjord"),
            (">start screensaver", Command::Screensaver, "Press any key"),
            ("fjord", Command::Screensaver, "once"),
            ("murmuration", Command::Screensaver, "Fjord"),
            ("power off", Command::Power(PowerAct::Off), "confirmation"),
            ("reboot", Command::Power(PowerAct::Restart), "confirmation"),
            ("next wallpaper", Command::Wallpaper, "background"),
        ] {
            query(&mut win, text);
            handle
                .read_with(cx, |v, _| {
                    let item = v.selected_item().unwrap_or_else(|| panic!("no match for {text}"));
                    assert_eq!(item.kind, ItemKind::Command(command), "{text}");
                    assert!(item.subtitle.contains(state), "{text} {}", item.subtitle);
                })
                .unwrap();
        }
        for (text, slug, related) in [
            ("display", "displays", Command::Scale),
            ("network", "network", Command::Wifi(on)),
            ("sound", "sound", Command::Volume(!on)),
            ("power", "power", Command::Power(PowerAct::Sleep)),
        ] {
            query(&mut win, text);
            handle
                .read_with(cx, |v, _| {
                    assert_eq!(
                        v.selected_item().unwrap().id,
                        format!("crowbar-studio-settings://{slug}")
                    );
                    assert!(
                        v.matches
                            .iter()
                            .take(8)
                            .any(|hit| v.items[hit.index].kind == ItemKind::Command(related))
                    );
                })
                .unwrap();
        }
    }
}

#[gpui::test]
fn wake_on_mouse_opens_power_and_start_screensaver_remains_a_separate_choice(cx: &mut TestAppContext) {
    let (_, handle, mut win) = opened(cx);
    for text in ["wake on mouse", ":screensaver"] {
        query(&mut win, text);
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.selected_item().unwrap().id, "crowbar-studio-settings://power");
            })
            .unwrap();
    }
    query(&mut win, "screensaver");
    handle
        .read_with(cx, |v, _| {
            assert_eq!(v.selected_item().unwrap().kind, ItemKind::Command(Command::Screensaver));
            assert!(
                v.matches
                    .iter()
                    .take(8)
                    .any(|hit| v.items[hit.index].id == "crowbar-studio-settings://power")
            );
        })
        .unwrap();
}

#[gpui::test]
fn an_explicit_state_never_changes_the_device_the_other_way(cx: &mut TestAppContext) {
    let seen = requests(cx, json!({"ok":true}), |win| {
        for (on, phrases) in [
            (
                true,
                &[
                    "turn on wifi",
                    "wifi on",
                    "turn on bluetooth",
                    "unmute mic",
                    "unmute volume",
                    "mic unmute",
                    "volume unmute",
                    "turn transfer on",
                    "turn on nearby transfer",
                    "mic on",
                    "turn on microphone",
                    "volume on",
                    "turn sound on",
                ][..],
            ),
            (
                false,
                &[
                    "turn off wifi",
                    "wifi off",
                    "turn off bluetooth",
                    "mute mic",
                    "mute volume",
                    "mic mute",
                    "silence",
                    "transfer off",
                    "turn off nearby transfer",
                    "mic off",
                    "turn microphone off",
                    "volume off",
                    "turn off sound",
                ][..],
            ),
        ] {
            win.update(|w, cx| {
                w.root::<Launcher>().unwrap().unwrap().update(cx, |view, cx| {
                    view.model.update(cx, |m, _| m.quick_status = devices(on));
                    view.set_apps(view.model.read(cx).apps.clone(), cx);
                });
            });
            for &text in phrases {
                query(win, text);
                let tree = crowbar_ui::assert_window_tree(win);
                assert!(
                    tree.controls
                        .iter()
                        .any(|c| c.role == Role::ListBoxOption && c.name.contains("already")),
                    "{text}"
                );
                win.simulate_keystrokes("enter");
                win.run_until_parked();
                assert!(
                    win.update(|w, cx| w
                        .root::<Launcher>()
                        .unwrap()
                        .unwrap()
                        .read(cx)
                        .error
                        .as_ref()
                        .is_some_and(|e| e.starts_with("Already"))),
                    "{text}"
                );
            }
        }
    });
    assert!(seen.is_empty());
}

#[gpui::test]
fn a_saved_wallpaper_shows_the_notice_and_counts_one_use(cx: &mut TestAppContext) {
    for notice in [None, Some("Check the theme in Terminal.")] {
        let reply = json!({"ok":true,"theme_id":"nullkeel-dark","revision":4,"notice":notice});
        let seen = requests(cx, reply, |win| {
            query(win, "cycle wallpaper");
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            win.update(|w, cx| {
                let view = w.root::<Launcher>().unwrap().unwrap();
                let v = view.read(cx);
                assert!(!v.busy);
                assert_eq!(w.is_layer_mapped(), notice.is_some());
                assert_eq!(v.error.as_deref(), notice);
                assert_eq!(v.model.read(cx).launcher_history.usage.entries().len(), 1);
            });
            if let Some(message) = notice {
                assert!(crowbar_ui::assert_window_tree(win).find(Role::Alert, message).is_some());
            }
        });
        assert_eq!(seen, [json!({"op":"cycle_background"})]);
    }
}

#[gpui::test]
fn a_refusal_is_inline_and_keeps_the_search_open(cx: &mut TestAppContext) {
    for (text, keys, expected) in [
        ("wifi off", "enter", json!({"op":"set_wifi_power","powered":false})),
        ("mute", "enter", json!({"op":"toggle_mute"})),
        ("mute mic", "enter", json!({"op":"toggle_mic_mute"})),
        (">bt", "enter", json!({"op":"set_bluetooth_power","powered":false})),
        (
            "localsend",
            "enter",
            json!({"op":"set_transfer_discoverable","discoverable":false}),
        ),
        ("next wallpaper", "enter", json!({"op":"cycle_background"})),
        ("restart", "enter enter", json!({"op":"power","action":"reboot"})),
    ] {
        let seen = requests(cx, json!({"ok":false,"error":"Refused"}), |win| {
            query(win, text);
            win.simulate_keystrokes(keys);
            win.run_until_parked();
            assert!(
                win.update(|w, cx| {
                    let view = w.root::<Launcher>().unwrap().unwrap();
                    let v = view.read(cx);
                    w.is_layer_mapped()
                        && !v.busy
                        && v.query == text
                        && v.confirming.is_none()
                        && v.error.as_ref().is_some_and(|e| e.contains("Refused"))
                }),
                "{text}"
            );
        });
        assert_eq!(seen, [expected], "{text}");
    }
}

#[gpui::test]
fn scale_uses_the_active_output_and_back_preserves_the_original_query(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    let (adapter, peer) = scripted(vec![(
        r#"{"op":"configure_output","name":"DP-1","scale":126}"#,
        &[r#"{"reply":"ok"}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        m.quick_status = devices(true);
    });
    cx.update(|cx| refresh_entries(&model, cx));
    query(&mut win, "dpi");
    for keys in [
        "enter down escape",
        "tab backspace",
        "menu 2 0 0 backspace backspace backspace backspace",
    ] {
        win.simulate_keystrokes(keys);
        handle
            .read_with(cx, |v, _| {
                assert!(v.menu.is_none());
                assert_eq!(v.query, "dpi");
                assert_eq!(v.selected_item().unwrap().kind, ItemKind::Command(Command::Scale));
            })
            .unwrap();
    }
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Heading, "Display Scale · DP-1").is_some());
    assert!(tree.find(Role::MenuItem, "100% · Current").is_some());
    handle
        .read_with(cx, |v, _| {
            let menu = v.menu.as_ref().unwrap();
            assert_eq!(menu.matches.len(), 41);
            for i in 0..41 {
                assert!(
                    menu.action(i)
                        .unwrap()
                        .label()
                        .starts_with(&format!("{}%", 100 + i * 5))
                );
            }
        })
        .unwrap();
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_none());
        assert_eq!(m.quick_status.display_scale.scale_of("DP-1"), Some(126));
    });
    peer.join().unwrap();
}

#[gpui::test]
fn text_size_lists_every_stop_marks_the_current_one_and_saves_the_choice(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;

    let reply = json!({"ok":true,"theme_id":"nullkeel-dark","revision":4});
    let seen = requests(cx, reply, |win| {
        for text in ["font size", "text size", "larger text"] {
            query(win, text);
            win.update(|w, cx| {
                let view = w.root::<Launcher>().unwrap().unwrap();
                assert_eq!(
                    view.read(cx).selected_item().unwrap().kind,
                    ItemKind::Command(Command::TextSize),
                    "{text}"
                );
            });
        }
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(Role::Heading, "Text Size").is_some());
        assert!(tree.find(Role::MenuItem, "13 px · Current").is_some());
        win.update(|w, cx| {
            let view = w.root::<Launcher>().unwrap().unwrap();
            let v = view.read(cx);
            let menu = v.menu.as_ref().unwrap();
            let labels = (0..menu.matches.len())
                .map(|index| menu.action(index).unwrap().label().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(labels, TextSize::STOPS.map(|size| size.to_string()));
            assert_eq!(menu.selected, 2);
        });
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        win.update(|w, cx| {
            let view = w.root::<Launcher>().unwrap().unwrap();
            assert_eq!(view.read(cx).error.as_deref(), Some("Already set. No change needed."));
        });
        win.simulate_keystrokes("enter down down enter");
        win.run_until_parked();
        assert!(!win.update(|w, _| w.is_layer_mapped()));
    });
    assert_eq!(seen, [json!({"op":"set_text_size","px":15})]);
}

#[gpui::test]
fn shell_tools_dismiss_search_before_the_existing_surface_opens(cx: &mut TestAppContext) {
    use crate::compositor::Kind;
    for (text, command) in [
        (">capture", Command::Screenshot),
        ("print screen", Command::Screenshot),
        ("shot", Command::Screenshot),
        ("edit last screenshot", Command::EditLastScreenshot),
        (">recent screenshot", Command::EditLastScreenshot),
        ("record screen", Command::Record(false)),
        ("record", Command::Record(false)),
        ("paste", Command::Clipboard),
        ("unicode", Command::Characters),
        ("emoji", Command::Characters),
        (">theme switcher", Command::QuickThemes),
    ] {
        let (model, handle, mut win) = opened(cx);
        let (tx, rx) = crate::events::channel();
        model.update(cx, |m, _| m.tx = tx);
        query(&mut win, text);
        assert_eq!(
            handle
                .read_with(cx, |v, _| v.selected_item().unwrap().kind.clone())
                .unwrap(),
            ItemKind::Command(command),
            "{text}"
        );
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert!(!win.update(|w, _| w.is_layer_mapped()));
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        assert!(matches!(
            (command, rx.try_recv().unwrap()),
            (Command::Screenshot, Event::Screenshot)
                | (Command::EditLastScreenshot, Event::EditLastScreenshot)
                | (Command::Record(false), Event::RecordScreen)
                | (Command::Clipboard, Event::Picker(Kind::History))
                | (Command::Characters, Event::Picker(Kind::Characters))
                | (Command::QuickThemes, Event::ThemeSwitcher)
        ));
        assert!(rx.try_recv().is_err());
    }
}

#[gpui::test]
fn lock_screensaver_and_turning_off_yolo_use_fulcrum_while_turning_it_on_only_opens_the_picker(
    cx: &mut TestAppContext,
) {
    let (model, _, mut win) = opened(cx);
    let (tx, rx) = crate::events::channel();
    model.update(cx, |m, _| m.tx = tx);
    query(&mut win, ">yolo");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    cx.update(|cx| crate::handle_events(&model, vec![rx.try_recv().unwrap()], cx));
    assert!(model.read_with(cx, |m, _| m.popover::<crate::yolo::YoloPopover>().is_some()));
    for (text, op) in [
        ("lock", r#"{"op":"lock"}"#),
        ("screensaver", r#"{"op":"start_screensaver"}"#),
        ("shield", r#"{"op":"yolo_mode_off"}"#),
    ] {
        let (model, _, mut win) = opened(cx);
        let (tx, rx) = crate::events::channel();
        model.update(cx, |m, _| m.tx = tx);
        let (adapter, peer) = scripted(vec![(op, &[r#"{"reply":"ok"}"#])]);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        });
        cx.update(|cx| {
            crate::handle_events(
                &model,
                vec![Event::RootState(RootState {
                    yolo: true,
                    until: None,
                    allowances: Vec::new(),
                })],
                cx,
            )
        });
        query(&mut win, text);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        if text == "shield" {
            cx.update(|cx| crate::handle_events(&model, vec![rx.try_recv().unwrap()], cx));
            win.run_until_parked();
        }
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
        model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
        peer.join().unwrap();
    }
}

#[gpui::test]
fn an_unavailable_screensaver_leaves_the_launcher_open_with_the_reason(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    let (adapter, peer) = scripted(vec![(
        r#"{"op":"start_screensaver"}"#,
        &[r#"{"reply":"error","message":"The screensaver is unavailable in this image."}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    query(&mut win, "fjord");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            assert!(!v.busy);
            assert!(
                v.error
                    .as_ref()
                    .is_some_and(|e| e.contains("unavailable in this image"))
            );
        })
        .unwrap();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
    peer.join().unwrap();
}

#[gpui::test]
fn scale_selection_cannot_follow_a_removed_output(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.quick_status = devices(true));
    cx.update(|cx| refresh_entries(&model, cx));
    query(&mut win, "display scale");
    win.simulate_keystrokes("enter down");
    model.update(cx, |m, _| m.quick_status.display_scale.outputs[0].name = "DP-2".into());
    cx.update(|cx| refresh_entries(&model, cx));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    handle
        .read_with(cx, |v, _| {
            assert!(v.menu.is_none() && !v.busy);
            assert!(
                v.error
                    .as_ref()
                    .is_some_and(|message| message.contains("Display changed"))
            );
        })
        .unwrap();
    assert!(model.read_with(cx, |m, _| m.quick_requests.pending().is_none()));
}

#[gpui::test]
fn late_power_refusal_does_not_take_focus_from_another_window_or_workspace(cx: &mut TestAppContext) {
    for change in ["window", "workspace", "visit"] {
        let seen = requests(cx, json!({"ok":false,"error":"Refused"}), |win| {
            query(win, "restart");
            win.simulate_keystrokes("enter");
            win.update(|w, cx| {
                let view = w.root::<Launcher>().unwrap().unwrap();
                view.update(cx, |launcher, cx| {
                    assert_eq!(launcher.confirming, Some(PowerAct::Restart));
                    launcher.open(w, cx);
                    launcher.model.update(cx, |m, _| match change {
                        "window" => m.snapshot.active.address = "another".into(),
                        "workspace" => m.snapshot.workspace += 1,
                        _ => m.snapshot.visiting = Some("another".into()),
                    });
                });
            });
            win.run_until_parked();
            assert!(!win.update(|w, _| w.is_layer_mapped()), "{change}");
        });
        assert_eq!(seen, [json!({"op":"power","action":"reboot"})]);
    }
}

#[gpui::test]
fn changing_display_scale_refreshes_the_current_mark_without_moving_the_selection(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| m.quick_status = devices(true));
    cx.update(|cx| refresh_entries(&model, cx));
    query(&mut win, "display scale");
    win.simulate_keystrokes("enter down");
    model.update(cx, |m, _| m.quick_status.display_scale.outputs[0].scale_120 = 132);
    cx.update(|cx| refresh_entries(&model, cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::MenuItem, "110% · Current").is_some());
    assert!(tree.find(Role::MenuItem, "100% · Current").is_none());
    handle
        .read_with(cx, |v, _| {
            let menu = v.menu.as_ref().unwrap();
            assert_eq!(menu.action(menu.selected).unwrap().label(), "105%");
        })
        .unwrap();
}

#[gpui::test]
fn right_clicking_a_busy_control_without_hovering_cancels_a_power_question(cx: &mut TestAppContext) {
    use crate::quick_status::{Change, DeviceRequest};
    let seen = requests(cx, json!({"ok":true}), |win| {
        query(win, ">re");
        win.simulate_keystrokes("down enter");
        win.run_until_parked();
        let (control, scale) = win.update(|w, cx| {
            let view = w.root::<Launcher>().unwrap().unwrap();
            let v = view.read(cx);
            assert_eq!(v.confirming, Some(PowerAct::Restart));
            let name = v
                .matches
                .iter()
                .map(|hit| &v.items[hit.index])
                .find(|item| matches!(item.kind, ItemKind::Command(command) if command.is_control()))
                .unwrap()
                .title
                .clone();
            v.model
                .clone()
                .update(cx, |m, _| m.quick_requests.enqueue(DeviceRequest::Set(Change::Mute)));
            (name, w.scale_factor())
        });
        let at = crowbar_ui::assert_window_tree(win)
            .find(Role::ListBoxOption, &control)
            .unwrap()
            .center_logical(scale)
            .unwrap();
        win.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        win.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
        win.run_until_parked();
        win.update(|w, cx| {
            let view = w.root::<Launcher>().unwrap().unwrap();
            let v = view.read(cx);
            assert_eq!(v.selected_item().unwrap().title, control);
            assert_eq!(v.error.as_deref(), Some(crate::launcher::CHECKING_DEVICES));
            assert!(v.confirming.is_none());
        });
    });
    assert!(seen.is_empty());
}

#[gpui::test]
fn checking_devices_clears_after_a_read_or_a_refused_quick_settings_change(cx: &mut TestAppContext) {
    for refresh in [true, false] {
        let reply = if refresh {
            json!({"ok":true, "wifi":{"available":true, "powered":true}})
        } else {
            json!({"ok":false, "error":"Radio unavailable"})
        };
        let seen = requests(cx, reply, |win| {
            query(win, ">wifi");
            let (tx, rx) = crate::events::channel();
            win.update(|w, cx| {
                w.root::<Launcher>().unwrap().unwrap().update(cx, |v, cx| {
                    v.model.update(cx, |m, _| m.tx = tx);
                    if refresh {
                        v.read_devices(cx);
                    } else {
                        drop(crate::quick_settings::change(
                            &v.model,
                            crate::quick_status::Change::Bluetooth(false),
                            cx,
                        ));
                    }
                    v.open(w, cx);
                    assert_eq!(v.error.as_deref(), Some(crate::launcher::CHECKING_DEVICES));
                });
            });
            win.run_until_parked();
            let view = win.update(|w, _| w.root::<Launcher>().unwrap().unwrap());
            win.cx.update(|cx| {
                let model = view.read(cx).model.clone();
                if !refresh {
                    crate::handle_events(&model, vec![rx.try_recv().unwrap()], cx);
                }
                let v = view.read(cx);
                assert!(!v.devices_failed);
                assert!(v.error.is_none());
                assert_eq!(v.selected_item().unwrap().kind, ItemKind::Command(Command::Wifi(true)));
            });
        });
        if refresh {
            assert_eq!(seen, [json!({"op":"quick_status"}), json!({"op":"transfer_status"})]);
        } else {
            assert_eq!(seen, [json!({"op":"set_bluetooth_power","powered":false})]);
        }
    }
}

#[gpui::test]
fn a_failed_refresh_removes_stale_controls_and_explains_why(cx: &mut TestAppContext) {
    let seen = requests(cx, json!({"ok":false, "error":"Service offline"}), |win| {
        query(win, ">wifi");
        assert!(win.update(|w, cx| {
            w.root::<Launcher>()
                .unwrap()
                .unwrap()
                .read(cx)
                .selected_item()
                .is_some()
        }));
        win.update(|w, cx| {
            w.root::<Launcher>().unwrap().unwrap().update(cx, |view, cx| {
                view.read_devices(cx);
                view.open(w, cx);
                assert!(
                    view.error
                        .as_ref()
                        .is_some_and(|message| message.starts_with("Checking devices"))
                );
            });
        });
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert!(tree.find(Role::Alert, "Device controls unavailable").is_some());
        assert!(win.update(|w, cx| {
            w.root::<Launcher>()
                .unwrap()
                .unwrap()
                .read(cx)
                .selected_item()
                .is_none()
        }));
        win.simulate_keystrokes("enter");
        query(win, ">restart");
        win.simulate_keystrokes("enter");
        assert!(win.update(|w, cx| w.root::<Launcher>().unwrap().unwrap().read(cx).confirming.is_some()));
        win.simulate_keystrokes("escape");
    });
    assert_eq!(seen, [json!({"op":"quick_status"})]);
}

#[gpui::test]
fn lever_settings_can_supply_a_global_frame_but_cannot_have_an_override(cx: &mut TestAppContext) {
    use crate::compositor::{Client, PlacementTarget, Snapshot, Workspace};
    let (model, handle, mut win) = opened(cx);
    let id = crowbar_protocol::settings::SettingsApp::LeverSettings.app_id();
    let snapshot = Snapshot {
        workspace: 1,
        connected: true,
        clients: vec![Client {
            address: "0x1".into(),
            class: id.into(),
            workspace: Workspace { id: 1 },
            placement: PlacementTarget::Focused,
            ..Default::default()
        }],
        ..Default::default()
    };
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    query(&mut win, ">default opening");
    handle
        .read_with(cx, |view, _| {
            let item = view.selected_item().unwrap();
            assert_eq!(item.kind, ItemKind::Command(Command::Placement));
            assert!(!item.subtitle.contains("Use  for"), "{}", item.subtitle);
        })
        .unwrap();
    query(&mut win, ">default for focused app");
    assert!(
        handle
            .read_with(cx, |v, _| {
                !v.items
                    .iter()
                    .any(|entry| entry.kind == ItemKind::Command(Command::AppPlacement))
            })
            .unwrap()
    );
    query(&mut win, "#leversettings");
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        tree.find(Role::MenuItem, "Set as default opening place & size")
            .is_some()
    );
    assert!(
        !tree
            .controls
            .iter()
            .any(|row| row.name.starts_with("Set as default for "))
    );
}

#[gpui::test]
fn placement_commands_and_window_actions_send_only_the_selected_identity_to_the_person(cx: &mut TestAppContext) {
    use crate::compositor::{Client, PlacementTarget, Snapshot, Workspace};
    for (text, keys, id, per_app) in [
        (">default opening", "enter", "0x1", false),
        (">default for focused app", "enter", "0x1", true),
        ("#notes", "tab down down down enter", "0x2", false),
        ("#notes", "tab down down down down enter", "0x2", true),
    ] {
        let seen = requests(cx, json!({"ok":true}), |win| {
            win.update(|w, cx| {
                let model = w.root::<Launcher>().unwrap().unwrap().read(cx).model.clone();
                let client = |id: &str, title: &str, placement| Client {
                    address: id.into(),
                    class: "org.example.Writer".into(),
                    title: title.into(),
                    workspace: Workspace { id: 1 },
                    placement,
                    ..Default::default()
                };
                let snapshot = Snapshot {
                    clients: vec![
                        client("0x1", "Draft", PlacementTarget::Focused),
                        client("0x2", "Notes", PlacementTarget::Available),
                        client("0x3", "Ineligible", PlacementTarget::Unavailable),
                    ],
                    workspace: 1,
                    connected: true,
                    ..Default::default()
                };
                model.update(cx, |m, _| m.update_snapshot(snapshot));
                let apps = model.read(cx).apps.clone();
                w.root::<Launcher>()
                    .unwrap()
                    .unwrap()
                    .update(cx, |view, cx| view.set_apps(apps, cx));
            });
            query(win, "#Ineligible");
            win.simulate_keystrokes("tab");
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            assert!(
                tree.find(Role::MenuItem, "Set as default opening place & size")
                    .is_none()
            );
            win.simulate_keystrokes("escape");
            query(win, text);
            win.simulate_keystrokes(keys);
        });
        let mut expected = json!({"op":"capture_window_placement","window":id});
        if per_app {
            expected["app_id"] = json!("org.example.Writer");
        }
        assert_eq!(seen, [expected], "{text} {keys}");
    }
}

#[gpui::test]
fn the_record_command_stops_a_recording_that_is_under_way(cx: &mut TestAppContext) {
    use crowbar_protocol::recorder::{State, Target};
    let (model, handle, mut win) = opened(cx);
    let target = Target::Display { output: "DP-1".into() };
    let shown = |win: &mut VisualTestContext| {
        query(win, "record screen");
        handle
            .read_with(win, |v, _| {
                let item = v.selected_item().unwrap();
                (item.title.clone(), item.subtitle.clone(), item.kind.clone())
            })
            .unwrap()
    };
    let idle = "Record a region, window, or display";
    let saving = "The last recording is still being saved";
    let agents = |state: State| match state {
        State::Recording {
            id,
            target,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            ..
        } => State::Recording {
            id,
            target,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            camera: crowbar_protocol::recorder::Source::Off,
            thread: Some("t-1".into()),
        },
        other => other,
    };
    let runs = State::Recording {
        id: 1,
        target,
        elapsed_ms: 0,
        paused: false,
        desktop_sound: crowbar_protocol::recorder::Source::On,
        microphone: crowbar_protocol::recorder::Source::Off,
        camera: crowbar_protocol::recorder::Source::Off,
        thread: None,
    };
    for (state, title, subtitle, on) in [
        (State::Idle, "Record Screen", idle, false),
        (runs.clone(), "Stop Recording", "Save it to Videos/Recordings", true),
        (State::Saving, "Record Screen", saving, false),
        (State::Idle, "Record Screen", idle, false),
        (
            agents(runs),
            "Stop Recording",
            "The Agent's for New thread. It stays with that thread",
            true,
        ),
        (State::Saving, "Record Screen", idle, false),
        (State::Idle, "Record Screen", idle, false),
    ] {
        cx.update(|cx| {
            let event = crate::recorder::Event::State(state);
            crate::handle_events(&model, vec![Event::Recorder(event)], cx);
        });
        win.run_until_parked();
        let item = (title.into(), subtitle.into(), ItemKind::Command(Command::Record(on)));
        assert_eq!(shown(&mut win), item);
    }
}

#[gpui::test]
fn updates_is_always_a_command_says_how_many_are_ready_and_opens_them(cx: &mut TestAppContext) {
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, SOFTWARE_DESKTOP};

    let (model, view, mut win) = opened(cx);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let server = UnixListener::bind(&socket).unwrap();
    model.update(cx, |m, _| m.launcher_client = LauncherClient::with_socket(socket));
    for words in ["update", "upgrade", "software updates", "updates"] {
        query(&mut win, words);
        for (ready, says) in [(0, "Open Updates in Software"), (28, "28 ready")] {
            cx.update(|cx| crate::handle_events(&model, vec![Event::UpdatesReady(ready)], cx));
            win.run_until_parked();
            view.read_with(cx, |v, _| {
                let item = v.selected_item().unwrap();
                assert_eq!(
                    (item.title.as_str(), item.subtitle.as_str()),
                    ("Updates", says),
                    "{words}"
                );
            })
            .unwrap();
        }
    }
    win.simulate_keystrokes("enter");
    let (mut stream, _) = server.accept().unwrap();
    let line = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES).unwrap();
    let mut launch: Value = serde_json::from_slice(&line).unwrap();
    launch.as_object_mut().unwrap().remove("activation_token");
    assert_eq!(
        launch,
        json!({"op": "launch", "desktop": SOFTWARE_DESKTOP, "args": ["crowbar-packages://updates"]})
    );
    write_json_line(&mut stream, &json!({"ok": true})).unwrap();
}

fn ranked_with_an_app_named(items: &mut Vec<LauncherItem>, typed: &str, usage: &LauncherUsage) -> Vec<String> {
    items.push(LauncherItem::desktop(app_entry("named.desktop", &typed.to_uppercase())));
    let hits = ranked(items, &Query::parse(typed), usage, 100);
    let titles = hits.iter().map(|hit| items[hit.index].title.clone()).collect();
    items.pop();
    titles
}

fn chosen_before(item: &LauncherItem, typed: &str) -> LauncherUsage {
    let mut usage = LauncherUsage::default();
    for _ in 0..8 {
        usage.record(&item.id, usage_token(typed).as_deref(), 100).unwrap();
    }
    usage
}

fn list_of_themes() -> LauncherItem {
    LauncherItem::new(
        "crowbaros:themes".into(),
        "Themes →".into(),
        "Preview installed themes".into(),
        "theme themes color scheme palette appearance",
        ItemKind::Themes,
    )
}

#[gpui::test]
fn an_installed_app_comes_before_what_only_answers_to_its_name(cx: &mut TestAppContext) {
    let model = test_model(Vec::new(), cx);
    model.update(cx, |m, _| m.quick_status = devices(true));
    let mut items = model.read_with(cx, |m, _| entries(Vec::new(), m));
    items.push(list_of_themes());
    for (typed, title) in [
        ("zoom", "Display Scale →"),
        ("dpi", "Display Scale →"),
        ("scale", "Display Scale →"),
        ("font size", "Text Size →"),
        ("lock", "Lock Screen"),
        ("reboot", "Restart"),
        ("suspend", "Sleep"),
        ("halt", "Shut Down"),
        ("power off", "Shut Down"),
        ("screensaver", "Start Screensaver"),
        ("murmuration", "Start Screensaver"),
        ("shot", "Screenshot"),
        ("record", "Record Screen"),
        ("upgrade", "Updates"),
        ("wireless", "Turn Off Wi-Fi"),
        ("bt", "Turn Off Bluetooth"),
        ("volume", "Mute Volume"),
        ("mic", "Mute Microphone"),
        ("wifi off", "Turn Off Wi-Fi"),
        ("localsend off", "Hide Nearby Transfer"),
        ("apps", "Applications →"),
        ("theme", "Themes →"),
        ("palette", "Themes →"),
        ("display", "Displays"),
        ("wake on mouse", "Power"),
    ] {
        let answers = |item: &&LauncherItem| item.title == title;
        for usage in [
            LauncherUsage::default(),
            chosen_before(items.iter().find(answers).unwrap(), typed),
        ] {
            let alone = ranked(&items, &Query::parse(typed), &usage, 100);
            assert_eq!(items[alone[0].index].title, title, "{typed}");
            let order = ranked_with_an_app_named(&mut items, typed, &usage);
            assert_eq!(order[..2], [typed.to_uppercase().as_str(), title], "{typed}");
        }
    }
}

#[gpui::test]
fn an_installed_app_leaves_a_command_with_its_very_name_where_it_was(cx: &mut TestAppContext) {
    let model = test_model(Vec::new(), cx);
    model.update(cx, |m, _| m.quick_status = devices(true));
    let mut items = model.read_with(cx, |m, _| entries(Vec::new(), m));
    items.push(list_of_themes());
    for (typed, title) in [
        ("restart", "Restart"),
        ("sleep", "Sleep"),
        ("shut down", "Shut Down"),
        ("lock screen", "Lock Screen"),
        ("screenshot", "Screenshot"),
        ("updates", "Updates"),
        ("record screen", "Record Screen"),
        ("display scale", "Display Scale →"),
        ("text size", "Text Size →"),
        ("applications", "Applications →"),
        ("themes", "Themes →"),
        ("themes →", "Themes →"),
    ] {
        let command = items.iter().find(|item| item.title == title).unwrap();
        let usage = chosen_before(command, typed);
        let order = ranked_with_an_app_named(&mut items, typed, &usage);
        assert_eq!(order[..2], [title, typed.to_uppercase().as_str()], "{typed}");
    }
}
