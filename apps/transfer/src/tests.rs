// SPDX-License-Identifier: MIT

use super::{Control, Page, TransferApp, TransferModel, bind_text_input_keys, bootstrap_app, control_id, key_bindings};
use crowbar_actions::time_format::TimeFormat;
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_protocol::{
    quote,
    transfer::{self, Event, TransferRecord},
};
use crowbar_ui::assert_window_tree;
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use std::collections::BTreeSet;
use std::{os::unix::net::UnixListener, time::Instant};

#[test]
fn repeated_receipt_actions_have_distinct_accessibility_ids() {
    let controls = [
        Control::AskAgent("text".into()),
        Control::AskAgent("file".into()),
        Control::Cancel("first".into()),
        Control::Cancel("second".into()),
        Control::Revoke("a".repeat(64)),
        Control::Revoke("b".repeat(64)),
        Control::Page(Page::Recent),
        Control::Page(Page::Settings),
    ];
    let ids: BTreeSet<_> = controls.iter().map(control_id).collect();
    assert_eq!(ids.len(), controls.len());
}

fn window(cx: &mut TestAppContext) -> (Entity<TransferApp>, &mut VisualTestContext) {
    cx.update(|cx| {
        bootstrap_app(cx);
        bind_text_input_keys(cx);
        cx.bind_keys(key_bindings());
    });
    let (app, cx) = cx.add_window_view(|w, cx| {
        let mut app = TransferApp::new(Vec::new(), w, cx);
        app.session.connected = true;
        app.model.config.discoverable = true;
        app
    });
    cx.run_until_parked();
    (app, cx)
}

fn receipt(text: Option<&str>) -> TransferRecord {
    TransferRecord {
        id: "incoming".into(),
        sender: "Studio".into(),
        text: text.map(str::to_owned),
        fingerprint: "ab".repeat(32),
        verified: true,
        timestamp: 1_760_000_000,
        ..Default::default()
    }
}

fn click(cx: &mut VisualTestContext, role: Role, name: &str) {
    let tree = assert_window_tree(cx);
    let control = tree.find(role, name).unwrap_or_else(|| panic!("missing {name}"));
    let scale = cx.update(|w, _| w.scale_factor());
    cx.simulate_click(control.center_logical(scale).unwrap(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_send_form_explains_unavailable_actions_and_exposes_each_choice(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.simulate_resize(size(px(900.), px(820.)));
    let send = assert_window_tree(cx);
    send.assert_visible(Role::TabList, "Transfer pages");
    for name in ["Send", "Recent", "Settings", "Browser Drop"] {
        assert_eq!(send.assert_visible(Role::Tab, name).selected, Some(name == "Send"));
    }
    assert!(!send.assert_visible(Role::Button, "Refresh").disabled);
    assert!(send.assert_visible(Role::Button, "Send").disabled);
    send.assert_visible(Role::Status, "Choose a device first.");
    assert_eq!(
        send.assert_visible(Role::Status, "Looking for devices")
            .value
            .as_deref(),
        Some("Open LocalSend or Transfer on another device connected to the same network.")
    );
    send.assert_visible(Role::Button, "Choose files").click(cx);
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories);
        Some(vec!["/example/notes.txt".into()])
    });
    let picked = assert_window_tree(cx);
    picked
        .assert_visible(Role::Button, "Remove /example/notes.txt")
        .click(cx);
    let removed = assert_window_tree(cx);
    assert!(removed.find(Role::Button, "Remove /example/notes.txt").is_none());
    assert!(!removed.assert_visible(Role::Button, "Choose folders").disabled);
    cx.simulate_keystrokes("ctrl-shift-o");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
    removed.assert_visible(Role::TextInput, "Text or URL to send").click(cx);
    cx.simulate_input("Hello");
    let form = assert_window_tree(cx);
    let field = form.assert_visible(Role::TextInput, "Text or URL to send");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("Hello"));
    form.assert_visible(Role::Tab, "Recent").click(cx);
    let recent = assert_window_tree(cx);
    assert_eq!(recent.assert_visible(Role::Tab, "Recent").selected, Some(true));
    recent.assert_visible(Role::Status, "No recent transfers");
    cx.simulate_keystrokes("ctrl-3");
    let settings = assert_window_tree(cx);
    assert!(settings.assert_visible(Role::Tab, "Settings").focused);
    settings.assert_visible(Role::Status, "No trusted devices");
    for name in ["Device display name", "Download folder"] {
        assert!(!settings.assert_visible(Role::TextInput, name).disabled);
    }
    assert!(!settings.assert_visible(Role::Button, "Save settings").disabled);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session.connected = false;
            cx.notify();
        });
    });
    let offline = assert_window_tree(cx);
    assert!(offline.assert_visible(Role::Switch, "Discoverable").disabled);
    assert!(offline.assert_visible(Role::Button, "Save settings").disabled);
    offline.assert_visible(Role::Status, "Transfer service unavailable. Reconnecting…");
    cx.simulate_keystrokes("ctrl-1");
    let waiting = assert_window_tree(cx);
    waiting.assert_visible(Role::Status, "Waiting for the transfer service.");
    waiting.assert_visible(Role::Status, "Connecting to Transfer…");
    cx.simulate_keystrokes("ctrl-4");
    let browser = assert_window_tree(cx);
    assert_eq!(browser.assert_visible(Role::Tab, "Browser Drop").selected, Some(true));
    assert!(browser.assert_visible(Role::Button, "Start sharing").disabled);
    browser.assert_visible(Role::Status, "Connect to a local network, then refresh.");
}

#[gpui::test]
fn repeated_actions_identify_the_receipt_and_the_transfer_they_affect(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.simulate_resize(size(px(900.), px(1280.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            for (id, text) in [("a", "First note"), ("b", "Second note")] {
                app.model.recent.push(TransferRecord {
                    id: id.into(),
                    ..receipt(Some(text))
                });
                app.model.active.push(transfer::Progress {
                    id: id.into(),
                    sending: true,
                    received: 5,
                    total: Some(15),
                });
            }
            app.model.outgoing.push(transfer::SendRecord {
                id: "failed".into(),
                alias: "Tablet".into(),
                fingerprint: "a".repeat(64),
                timestamp: 1_760_000_000,
                outcome: transfer::SendOutcome::Failed {
                    message: "Connection lost".into(),
                },
            });
            cx.notify();
        });
    });
    cx.simulate_keystrokes("ctrl-2");
    let tree = assert_window_tree(cx);
    for (index, text) in [(1, "First note"), (2, "Second note")] {
        let heading = format!("Received from Studio · {index} of 2");
        let group = tree.assert_visible(Role::Group, &heading);
        assert!(group.value.as_ref().unwrap().ends_with(text));
        tree.assert_visible(Role::Button, &format!("Ask Agent · {heading}"));
        let sending = format!("Sending · {index} of 2");
        let job = tree.assert_visible(Role::ProgressIndicator, &sending);
        assert_eq!(job.numeric_value, Some(5.));
        assert_eq!(job.value.as_deref(), Some("5 B of 15 B"));
        assert!(
            !tree
                .assert_visible(Role::Button, &format!("Cancel · {sending}"))
                .disabled
        );
        tree.assert_visible(Role::Button, &format!("Copy · {heading}"))
            .click(cx);
        assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(text));
    }
    tree.assert_visible(Role::Status, "Could not send to Tablet · Connection lost");
}

#[gpui::test]
fn devices_with_matching_or_blank_names_keep_distinct_targets(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.simulate_resize(size(px(840.), px(920.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            for (index, name, digit) in [(1, "Tablet", "a"), (2, "Tablet", "b"), (3, " ", "c")] {
                app.model.peers.push(transfer::Peer {
                    fingerprint: digit.repeat(64),
                    alias: name.into(),
                    model: "Mobile".into(),
                    device_type: "mobile".into(),
                    address: format!("192.0.2.{index}"),
                    port: 53317,
                    protocol: "https".into(),
                    expires_at: 0,
                    trusted: false,
                });
            }
            cx.notify();
        });
    });
    let peers = [
        "Tablet · aaaaaaaa…aaaaaaaa",
        "Tablet · bbbbbbbb…bbbbbbbb",
        "Unnamed device · cccccccc…cccccccc",
    ];
    for peer in peers {
        assert_window_tree(cx).assert_visible(Role::RadioButton, peer).click(cx);
        let after = assert_window_tree(cx);
        for name in peers {
            let radio = after.assert_visible(Role::RadioButton, name);
            assert_eq!(radio.toggled, Some((peer == name).into()));
            assert!(radio.value.as_ref().unwrap().starts_with("Mobile · mobile"));
        }
        after.assert_visible(Role::Status, "Choose files, folders, or text to send.");
    }
}

#[gpui::test]
fn the_keyboard_visits_and_activates_tabs_fields_and_peer_selection(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.simulate_keystrokes("tab tab enter");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Transfer").is_some());
    assert_eq!(tree.find(Role::Tab, "Recent").unwrap().selected, Some(true));
    cx.simulate_keystrokes("tab space");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::TextInput, "Device display name").is_some());
    assert!(tree.find(Role::TextInput, "Download folder").is_some());
    assert_eq!(
        tree.find(Role::Switch, "Discoverable").unwrap().toggled,
        Some(true.into())
    );
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.apply_event(Event::Discovered {
                peer: transfer::Peer {
                    fingerprint: "a".repeat(64),
                    alias: "Tablet".into(),
                    model: "Mobile".into(),
                    device_type: "mobile".into(),
                    address: "192.0.2.1".into(),
                    port: 53317,
                    protocol: "https".into(),
                    expires_at: 0,
                    trusted: false,
                },
            });
            app.snippet.update(cx, |input, cx| input.set_text("Hello", cx));
            cx.notify();
        });
    });
    cx.simulate_keystrokes("ctrl-1 tab tab tab tab tab space");
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::RadioButton, "Tablet").unwrap().toggled,
        Some(true.into())
    );
    assert!(!tree.find(Role::Button, "Send").unwrap().disabled);
    cx.simulate_keystrokes("shift-tab");
    cx.update(|w, cx| assert!(app.read(cx).controls.get(&Control::Refresh).unwrap().is_focused(w)));
}

#[gpui::test]
fn revoke_distinguishes_trusted_devices_even_when_they_have_no_name(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            for digit in ["a", "b"] {
                app.model.config.trusted_peers.push(transfer::TrustedPeer {
                    fingerprint: digit.repeat(64),
                    ..Default::default()
                });
            }
            cx.notify();
        });
    });
    cx.simulate_keystrokes("ctrl-3");
    let tree = assert_window_tree(cx);
    for pin in ["aaaaaaaa…aaaaaaaa", "bbbbbbbb…bbbbbbbb"] {
        let name = format!("Revoke trust for Unnamed device, {pin}");
        assert!(tree.find(Role::Button, &name).is_some());
    }
}

#[gpui::test]
fn trust_is_a_separate_choice_and_can_only_be_selected_for_a_verified_device(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.simulate_resize(size(px(440.), px(400.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.pending.push(receipt(Some("Check this first")));
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab tab tab tab tab space");
    let tree = assert_window_tree(cx);
    let review = tree.find(Role::Group, "Incoming transfer from Studio").unwrap();
    let details = review.value.as_deref().unwrap();
    assert!(details.contains("Check this first"));
    assert!(details.contains(&"ab".repeat(32)));
    assert_eq!(
        tree.find(Role::Switch, "Trust this device").unwrap().toggled,
        Some(true.into())
    );
    assert!(tree.find(Role::Button, "Decline").is_some());
    cx.simulate_keystrokes("tab");
    let tree = assert_window_tree(cx);
    let accept = tree.find(Role::Button, "Accept").unwrap();
    assert!(!accept.hidden && accept.bounds.is_some());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(app.model.pending.len(), 1);
            assert!(!app.session.submitting);
            app.model.pending[0].verified = false;
            app.trust_pending = None;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(
        assert_window_tree(cx)
            .find(Role::Switch, "Trust this device")
            .unwrap()
            .disabled
    );
}

#[gpui::test]
fn review_buttons_send_one_decision_for_the_current_offer(cx: &mut TestAppContext) {
    use std::io::BufReader;
    use std::process::Command;
    use transfer::{Reply, Request, TransferStatus};

    const CHILD: &str = "CROWBAR_TEST_TRANSFER_REVIEW";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::review_buttons_send_one_decision_for_the_current_offer",
            ])
            .env(CHILD, "1")
            .env(transfer::SOCKET_ENV, dir.path().join("socket"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}");
        return;
    }

    let listener = UnixListener::bind(std::env::var_os(transfer::SOCKET_ENV).unwrap()).unwrap();
    let (app, cx) = window(cx);
    for (id, button, trust) in [
        ("one", "Accept", true),
        ("two", "Accept", false),
        ("three", "Decline", false),
    ] {
        let mut pending = receipt(Some("A message"));
        pending.id = id.into();
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.model.pending.push(pending);
                cx.notify();
            });
        });
        cx.run_until_parked();
        let socket = listener.try_clone().unwrap();
        let (send, received) = std::sync::mpsc::channel();
        let service = std::thread::spawn(move || {
            for reply in [
                if button == "Accept" {
                    Reply::Accepted { id: id.into() }
                } else {
                    Reply::Declined { id: id.into() }
                },
                Reply::Status {
                    status: TransferStatus::default(),
                },
                Reply::Devices { devices: Vec::new() },
            ] {
                let (mut stream, _) = socket.accept().unwrap();
                let request = transfer::read_request(&mut BufReader::new(&stream)).unwrap();
                send.send(request).unwrap();
                transfer::write_reply(&mut stream, &reply).unwrap();
            }
        });
        if trust {
            click(cx, Role::Switch, "Trust this device");
        }
        click(cx, Role::Button, button);
        let decision = if button == "Accept" {
            Request::Accept { id: id.into(), trust }
        } else {
            Request::Decline { id: id.into() }
        };
        for expected in [decision, Request::Status, Request::Devices] {
            assert_eq!(
                received.recv_timeout(std::time::Duration::from_secs(30)).unwrap(),
                expected
            );
        }
        service.join().unwrap();
        cx.update(|_, cx| {
            assert!(app.read(cx).model.pending.is_empty());
            assert!(app.read(cx).trust_pending.is_none());
        });
    }
}

#[gpui::test]
fn arrival_does_not_replace_the_clipboard_and_only_a_web_link_can_open(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("previous".into()));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.apply_event(Event::TransferCompleted {
                transfer: receipt(Some("A note")),
            });
            cx.notify();
        });
    });
    cx.simulate_keystrokes("ctrl-2");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Received from Studio").is_some());
    assert!(tree.find(Role::Button, "Open").is_none());
    assert!(tree.find(Role::Button, "Ask Agent").is_some());
    assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("previous"));
    click(cx, Role::Button, "Copy");
    assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("A note"));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.recent[0].text = Some("https://example.org".into());
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Button, "Open").is_some());
}

#[test]
fn the_agent_receives_the_paths_or_text_in_a_versioned_quote() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("quote");
    let listener = UnixListener::bind(&socket).unwrap();
    let service = std::thread::spawn(move || {
        for expected in ["A note", "/downloads/a\n/downloads/b"] {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = FramedStream::from_stream(stream, quote::MAX_FRAME);
            let deadline = Instant::now() + quote::DEFAULT_TIMEOUT;
            stream.handshake_before(VERSION_1, deadline).unwrap();
            let quote::QuoteRequest::Submit {
                text, metadata, images, ..
            } = stream.read_frame_before(deadline).unwrap();
            assert_eq!(text.as_deref(), Some(expected));
            assert_eq!(metadata.app.as_deref(), Some(super::activation::APP_ID));
            assert!(images.is_empty());
            stream.write_frame_before(&quote::QuoteReply::Ok, deadline).unwrap();
        }
    });
    let mut files = receipt(None);
    files.paths = vec!["/downloads/a".into(), "/downloads/b".into()];
    for record in [receipt(Some("A note")), files] {
        let request = TransferModel::agent_quote(&record).unwrap();
        quote::submit_to(&socket, &request, quote::DEFAULT_TIMEOUT).unwrap();
    }
    service.join().unwrap();
}

#[gpui::test]
fn an_open_receipt_follows_the_time_format(cx: &mut TestAppContext) {
    let (updates, heard) = async_channel::bounded(1);
    cx.update(|cx| crowbar_ui::time_format::install((), heard, cx));
    let (app, cx) = window(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.recent = vec![receipt(Some("Hello"))];
            app.model.page = Page::Recent;
            cx.notify();
        });
    });
    let at = chrono::DateTime::from_timestamp_secs(1_760_000_000)
        .unwrap()
        .with_timezone(&chrono::Local);
    for (format, style) in [
        (TimeFormat::TwelveHour, "%b %-d, %Y · %-I:%M %p · Hello"),
        (TimeFormat::TwentyFourHour, "%b %-d, %Y · %H:%M · Hello"),
    ] {
        updates.force_send(format).unwrap();
        cx.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let expected = at.format(style).to_string();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.value() == Some(expected.as_str())),
            "{expected}"
        );
    }
}

#[gpui::test]
fn the_first_send_event_already_labels_progress_as_sending(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.apply_event(Event::TransferStarted {
                id: "send".into(),
                sending: true,
            });
            cx.notify();
        });
    });
    cx.run_until_parked();
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::ProgressIndicator, "Sending").is_some());
    assert!(tree.find(Role::ProgressIndicator, "Receiving").is_none());
}

#[gpui::test]
fn keyboard_shortcuts_still_work_when_a_focused_approval_disappears(cx: &mut TestAppContext) {
    let (app, cx) = window(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.model.pending.push(receipt(Some("Incoming")));
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab tab tab tab tab tab");
    cx.update(|w, cx| {
        app.update(cx, |app, cx| {
            assert!(
                app.controls
                    .get(&Control::Accept("incoming".into()))
                    .unwrap()
                    .is_focused(w)
            );
            app.model.apply_event(Event::TransferStarted {
                id: "incoming".into(),
                sending: false,
            });
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-2");
    let tree = assert_window_tree(cx);
    assert_eq!(tree.find(Role::Tab, "Recent").unwrap().selected, Some(true));
}

#[gpui::test]
fn every_page_draws_its_text_at_the_persons_size_and_keeps_its_controls_apart(cx: &mut TestAppContext) {
    use crowbar_ui::{UiPalette, crowbar_theme::typography::TextSize};

    let (app, cx) = window(cx);
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    for (width, height) in [(520_f32, 420_f32), (900., 640.)] {
        cx.simulate_resize(size(px(width), px(height)));
        for page in ["Send", "Recent", "Settings"] {
            click(cx, Role::Tab, page);
            let mut widths = Vec::new();
            for text in [11, 13, 20] {
                let text_size = TextSize::new(text).unwrap();
                app.update(cx, |app, cx| {
                    app.set_palette(UiPalette::default().with_text_size(text_size), cx);
                });
                cx.run_until_parked();
                let at = format!("{page} at {width}x{height} and {text}px");
                let tree = assert_window_tree(cx);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                for control in tree.controls.iter().filter(|c| !c.hidden) {
                    if let Some(b) = control.bounds {
                        assert!(
                            b.x0 >= 0.
                                && b.y0 >= 0.
                                && b.x1 <= f64::from(width) * scale
                                && b.y1 <= f64::from(height) * scale,
                            "{at}: {} {b:?}",
                            control.name
                        );
                    }
                }
                let tab = tree.find(Role::Tab, page).unwrap().bounds.unwrap();
                assert_eq!(tab.height() / scale, f64::from(text_size.grow(34.)), "{at}");
                let label = f64::from(text_size.scale(13.) * std::f32::consts::GOLDEN_RATIO);
                assert!(
                    tab.height() / scale >= label - 0.5,
                    "{at}: a tab holds a line of its text"
                );
                widths.push(tab.width());
            }
            assert!(
                widths[0] < widths[1] && widths[1] < widths[2],
                "{page} at {width}: {widths:?}"
            );
        }
    }
}
