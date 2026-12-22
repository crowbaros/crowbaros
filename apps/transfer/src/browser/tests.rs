// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::transfer::{BrowserUrl, Reply, TransferRecord, read_request, write_reply};
use std::io::{BufReader, Read};
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn sharing() -> (Panel, BufReader<UnixStream>) {
    let (client, mut server) = UnixStream::pair().unwrap();
    server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let reply = Reply::BrowserStarted {
        url: BrowserUrl("http://192.0.2.1:9999/practice".into()),
    };
    write_reply(&mut server, &reply).unwrap();
    let session = Arc::new(BrowserSession::open_for_test(client).unwrap());
    let code = qr::Code::encode(session.url()).unwrap();
    let panel = Panel {
        status: BrowserDropStatus {
            active: true,
            staged_count: 0,
        },
        owner: Some(Owner { session, code }),
        ..Panel::default()
    };
    (panel, BufReader::new(server))
}

fn interface(n: u8) -> BrowserInterface {
    BrowserInterface {
        name: format!("adapter{n}"),
        address: [192, 0, 2, n].into(),
    }
}

fn file(id: &str) -> StagedFile {
    StagedFile {
        id: id.into(),
        name: "notes.txt".into(),
        length: 17,
    }
}

#[test]
fn refresh_preserves_the_selected_address_only_while_it_is_available() {
    let mut panel = Panel::default();
    panel.interfaces(vec![interface(1), interface(2)]);
    assert_eq!(panel.selected, Some(interface(1).address));
    panel.selected = Some(interface(2).address);
    panel.interfaces(vec![interface(3), interface(2)]);
    assert_eq!(panel.selected, Some(interface(2).address));
    panel.interfaces(vec![interface(3)]);
    assert_eq!(panel.selected, Some(interface(3).address));
    panel.interfaces(Vec::new());
    assert_eq!(panel.selected, None);
}

#[test]
fn closing_the_panel_disconnects_even_when_a_picker_holds_the_session() {
    let (panel, mut server) = sharing();
    let picker = Arc::clone(&panel.owner.as_ref().unwrap().session);
    assert!(panel.same_owner(&picker));
    drop(panel);
    assert_eq!(server.read(&mut [0]).unwrap(), 0);
    assert!(picker.stage("/example/notes.txt".into()).is_err());
}

#[test]
fn stop_supersedes_the_picker_and_waits_for_the_service_to_retire_the_link() {
    let (mut panel, mut server) = sharing();
    panel.operation = Operation::Editing;
    let picker = Arc::clone(&panel.owner.as_ref().unwrap().session);
    assert!(panel.editing(&picker));
    panel.snapshot(BrowserDropStatus::default());
    assert!(panel.status.active);
    let session = panel.stop().unwrap();
    assert!(!panel.editing(&picker));
    assert!(panel.stop().is_none());
    assert!(panel.status.active);
    write_reply(server.get_mut(), &Reply::BrowserStopped).unwrap();
    session.stop().unwrap();
    assert_eq!(read_request(&mut server).unwrap(), Request::BrowserStop);
    panel.disconnected();
    assert!(!panel.status.active);
    assert!(panel.owner.is_none());
    assert!(!panel.busy());
    assert_eq!(server.read(&mut [0]).unwrap(), 0);
}

#[test]
fn an_expired_session_discards_the_qr_downloads_progress_and_outstanding_picker() {
    let (mut panel, mut server) = sharing();
    let picker = Arc::clone(&panel.owner.as_ref().unwrap().session);
    panel.add(vec![file("one")]);
    let progress = Event::BrowserProgress {
        id: "upload".into(),
        name: "draft".into(),
        received: 12,
        total: 200,
    };
    panel.event(&progress);
    assert_eq!(panel.uploads["upload"].received, 12);
    panel.event(&Event::TransferCompleted {
        transfer: TransferRecord {
            id: "upload".into(),
            ..TransferRecord::default()
        },
    });
    assert!(panel.uploads.is_empty());
    panel.event(&progress);
    panel.event(&Event::BrowserDropChanged {
        status: BrowserDropStatus::default(),
    });
    assert_eq!(server.read(&mut [0]).unwrap(), 0);
    assert!(panel.owner.is_none());
    assert!(panel.staged.is_empty());
    assert!(!panel.same_owner(&picker));
    panel.event(&progress);
    assert!(panel.uploads.is_empty());
}

#[test]
fn staging_and_removal_preserve_distinct_ids_for_files_with_the_same_name() {
    let (mut panel, mut server) = sharing();
    let session = Arc::clone(&panel.owner.as_ref().unwrap().session);
    for id in ["left", "right"] {
        let path = format!("/{id}/notes.txt");
        let file = file(id);
        write_reply(server.get_mut(), &Reply::BrowserStaged { file: file.clone() }).unwrap();
        let added = session.stage(path.clone()).unwrap();
        assert_eq!(added, file);
        assert_eq!(read_request(&mut server).unwrap(), Request::BrowserStage { path });
        panel.add(vec![added]);
    }
    assert_eq!(panel.status.staged_count, 2);
    let id = String::from("left");
    write_reply(server.get_mut(), &Reply::BrowserUnstaged { id: id.clone() }).unwrap();
    session.unstage(id.clone()).unwrap();
    panel.remove(&id);
    assert_eq!(read_request(&mut server).unwrap(), Request::BrowserUnstage { id });
    assert_eq!(panel.staged, [file("right")]);
    assert_eq!(panel.status.staged_count, 1);
}

#[gpui::test]
fn the_browser_drop_panel_names_its_network_choice_warning_and_stop_state(cx: &mut gpui::TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};
    let mut panel = Panel {
        connected: true,
        ..Panel::default()
    };
    panel.interfaces(vec![interface(1), interface(2)]);
    panel.error = Some("Sharing failed.".into());
    cx.update(crowbar_ui::bootstrap_app);
    let (panel, window) = cx.add_window_view(|_, _| panel);
    window.simulate_resize(size(px(840.), px(680.)));
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Status, "Browser Drop is off");
    tree.assert_visible(Role::Alert, "Sharing failed.");
    tree.assert_visible(
        Role::Note,
        "Use a trusted network. Anyone with the link can send and download shared files over unencrypted HTTP.",
    );
    for name in ["Refresh", "Start sharing"] {
        assert!(!tree.assert_visible(Role::Button, name).disabled);
    }
    let first = "adapter1  ·  192.0.2.1";
    let second = "adapter2  ·  192.0.2.2";
    assert_eq!(tree.assert_visible(Role::RadioButton, first).toggled, Some(true.into()));
    tree.assert_visible(Role::RadioButton, second).click(window);
    let changed = assert_window_tree(window);
    assert_eq!(
        changed.assert_visible(Role::RadioButton, first).toggled,
        Some(false.into())
    );
    assert_eq!(
        changed.assert_visible(Role::RadioButton, second).toggled,
        Some(true.into())
    );
    assert!(changed.find(Role::Alert, "Sharing failed.").is_none());
    window.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.operation = Operation::Stopping;
            cx.notify();
        });
    });
    let stopping = assert_window_tree(window);
    stopping.assert_visible(Role::Status, "Stopping Browser Drop…");
    assert!(stopping.find(Role::Button, "Start sharing").is_none());
}

#[gpui::test]
fn dropping_files_on_shared_downloads_stages_them_only_while_ready(cx: &mut gpui::TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{ExternalPaths, FileDropEvent, Role, px, size};

    let (mut panel, mut server) = sharing();
    panel.connected = true;
    cx.update(crowbar_ui::bootstrap_app);
    let (panel, window) = cx.add_window_view(|_, _| panel);
    window.simulate_resize(size(px(880.), px(760.)));
    window.run_until_parked();
    let tree = assert_window_tree(window);
    let scale = window.update(|w, _| w.scale_factor());
    let mut position = tree
        .find(Role::Button, "Add files…")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    position.x -= px(160.);
    let paths = ["/left/notes.txt", "/right/notes.txt"];
    for operation in [Operation::Editing, Operation::Idle] {
        window.update(|_, cx| {
            panel.update(cx, |panel, cx| {
                panel.operation = operation;
                cx.notify();
            });
        });
        window.run_until_parked();
        if operation == Operation::Idle {
            for id in ["left", "right"] {
                write_reply(server.get_mut(), &Reply::BrowserStaged { file: file(id) }).unwrap();
            }
        }
        window.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.into_iter().map(PathBuf::from).collect()),
        });
        window.run_until_parked();
        window.simulate_event(FileDropEvent::Submit { position });
        window.run_until_parked();
        window.update(|_, cx| {
            let panel = panel.read(cx);
            if operation == Operation::Idle {
                assert_eq!(panel.staged, [file("left"), file("right")]);
                assert_eq!(panel.status.staged_count, 2);
            } else {
                assert!(panel.staged.is_empty() && panel.busy());
            }
        });
    }
    for path in paths {
        assert_eq!(
            read_request(&mut server).unwrap(),
            Request::BrowserStage { path: path.into() }
        );
    }
    let tree = assert_window_tree(window);
    tree.assert_visible(Role::Group, "Shared downloads");
    for i in 1..=2 {
        tree.assert_visible(Role::Button, &format!("Stop sharing notes.txt · {i} of 2"));
    }
    crowbar_ui::assert_window_omits(window, "practice");
}

#[gpui::test]
fn a_start_event_before_the_owner_reply_keeps_the_starting_control_visible(cx: &mut gpui::TestAppContext) {
    let mut panel = Panel {
        connected: true,
        operation: Operation::Starting,
        ..Panel::default()
    };
    panel.event(&Event::BrowserDropChanged {
        status: BrowserDropStatus {
            active: true,
            staged_count: 0,
        },
    });
    cx.update(crowbar_ui::bootstrap_app);
    let (_panel, window) = cx.add_window_view(|_, _| panel);
    window.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(window);
    assert!(
        tree.find(gpui::Role::Button, "Starting…")
            .is_some_and(|item| item.disabled)
    );
}

#[gpui::test]
fn a_window_keeps_the_qr_private_and_closes_the_owner_when_it_exits(cx: &mut gpui::TestAppContext) {
    use crate::{Page, TransferApp};
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, px, size};

    let (mut panel, mut server) = sharing();
    panel.connected = true;
    panel.add(vec![file("first")]);
    panel.event(&Event::BrowserProgress {
        id: "upload".into(),
        name: "picture.jpg".into(),
        received: 15,
        total: 60,
    });
    cx.update(crowbar_ui::bootstrap_app);
    let (app, window) = cx.add_window_view(|w, cx| {
        let mut app = TransferApp::new(Vec::new(), w, cx);
        app.model.page = Page::Browser;
        app.session.connected = true;
        app.browser.update(cx, |browser, _| *browser = panel);
        app
    });
    window.simulate_resize(size(px(440.), px(530.)));
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert!(
        tree.find(Role::Image, "QR code for the private Browser Drop link")
            .is_some()
    );
    assert!(tree.find(Role::Button, "Stop sharing").is_some());
    assert!(tree.find(Role::Button, "Stop sharing notes.txt").is_some());
    assert_eq!(
        tree.find(Role::ProgressIndicator, "Receiving picture.jpg")
            .unwrap()
            .numeric_value,
        Some(15.)
    );
    assert!(!tree.controls.iter().any(|item| item.name.contains("practice")));
    crowbar_ui::assert_window_omits(window, "practice");
    window.simulate_resize(size(px(880.), px(1000.)));
    let full = assert_window_tree(window);
    full.assert_visible(Role::Status, "Browser Drop is active");
    full.assert_visible(Role::Image, "QR code for the private Browser Drop link");
    full.assert_visible(Role::ProgressIndicator, "Receiving picture.jpg");
    for name in ["Stop sharing", "Copy link", "Add files…", "Stop sharing notes.txt"] {
        assert!(!full.assert_visible(Role::Button, name).disabled);
    }
    full.assert_visible(Role::Button, "Copy link").click(window);
    assert_window_tree(window).assert_visible(Role::Status, "Private link copied");
    crowbar_ui::assert_window_omits(window, "practice");
    window.update(|_, cx| {
        app.read(cx).browser.clone().update(cx, |panel, cx| {
            panel.event(&Event::BrowserProgress {
                id: "second".into(),
                name: "picture.jpg".into(),
                received: 20,
                total: 60,
            });
            cx.notify();
        });
    });
    let two = assert_window_tree(window);
    for index in 1..=2 {
        let name = format!("Receiving picture.jpg · {index} of 2");
        two.assert_visible(Role::ProgressIndicator, &name);
    }
    crowbar_ui::assert_window_omits(window, "practice");
    drop(app);
    window.update(|w, _| w.remove_window());
    window.run_until_parked();
    assert_eq!(server.read(&mut [0]).unwrap(), 0);
}

#[test]
fn disconnect_invalidates_the_selected_interface_and_any_pending_start() {
    let mut panel = Panel {
        connected: true,
        operation: Operation::Starting,
        ..Panel::default()
    };
    panel.interfaces(vec![interface(1)]);
    let revision = panel.revision;
    panel.offline();
    assert!(!panel.connected);
    assert!(panel.selected.is_none());
    assert!(!panel.busy());
    assert_ne!(panel.revision, revision);
}
