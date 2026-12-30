//! The primary selection, under the clipboard's rules: it moves
//! between the shell and every app.

use crate::common;

use std::io::{Read, Write};

use common::Compositor;
use crowbar_probe::Client;
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1,
            zwp_primary_selection_source_v1,
        },
        wayland::wl_seat,
    },
};

/// The manager and a device for the seat.
pub(super) fn device(client: &mut Client) -> (u32, u32) {
    let manager = client.bind(zwp_primary_selection_device_manager_v1::NAME, 1).unwrap();
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    let device = client.new_id(zwp_primary_selection_device_v1::NAME);
    client
        .request(
            manager,
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    (manager, device.0)
}

pub(super) fn select(client: &mut Client, manager: u32, device: u32, mime_type: &str) -> u32 {
    select_types(client, manager, device, &[mime_type], 0)
}

pub(super) fn select_types(client: &mut Client, manager: u32, device: u32, types: &[&str], serial: u32) -> u32 {
    let source = client.new_id(zwp_primary_selection_source_v1::NAME);
    client
        .request(
            manager,
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id: source },
        )
        .unwrap();
    for mime_type in types {
        client
            .request(
                source.0,
                zwp_primary_selection_source_v1::Request::Offer {
                    mime_type: (*mime_type).into(),
                },
            )
            .unwrap();
    }
    client
        .request(
            device,
            zwp_primary_selection_device_v1::Request::SetSelection {
                source: Some(ObjectId(source.0)),
                serial,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    source.0
}

/// The offer a device was last given, if any, and its MIME types.
fn last_selection(client: &mut Client, device: u32) -> Option<(u32, Vec<String>)> {
    client.roundtrip().unwrap();
    let selection = client
        .events
        .iter()
        .rev()
        .find(|event| event.object == device && event.name == "selection")?;
    let offer = match selection.args.as_slice() {
        [Arg::Object(Some(offer))] => offer.0,
        _ => return None,
    };
    let mime_types = client
        .events
        .iter()
        .filter(|event| event.object == offer && event.name == "offer")
        .filter_map(|event| match event.args.as_slice() {
            [Arg::String(Some(mime_type))] => Some(mime_type.clone()),
            _ => None,
        })
        .collect();
    Some((offer, mime_types))
}

#[test]
fn a_primary_selection_made_in_one_app_is_pasted_in_another() {
    let compositor = Compositor::start();
    let mut selector = compositor.app();
    let mut paster = compositor.app();
    let (manager, selector_device) = device(&mut selector);
    let (_, paster_device) = device(&mut paster);
    selector
        .open_toplevel("selector", "test.selector", (300, 200), 0xffff_0000)
        .unwrap();
    paster
        .open_toplevel("paster", "test.paster", (300, 200), 0xff00_00ff)
        .unwrap();
    let source = select(&mut selector, manager, selector_device, "text/plain");

    compositor.click(200, 200);
    let (offer, mime_types) = last_selection(&mut paster, paster_device).expect("an offer");
    assert_eq!(mime_types, ["text/plain"]);

    let (mut read_end, write_end) = std::io::pipe().unwrap();
    paster
        .request(
            offer,
            zwp_primary_selection_offer_v1::Request::Receive {
                mime_type: "text/plain".into(),
                fd: write_end.into(),
            },
        )
        .unwrap();
    paster.roundtrip().unwrap();
    selector.roundtrip().unwrap();
    let send = selector.take_event(source, "send").expect("the selector was asked");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("{:?}", send.args);
    };
    std::fs::File::from(fd.try_clone().unwrap())
        .write_all(b"selected words")
        .unwrap();
    drop(send);
    let mut pasted = String::new();
    read_end.read_to_string(&mut pasted).unwrap();
    assert_eq!(pasted, "selected words");

    selector
        .request(source, zwp_primary_selection_source_v1::Request::Destroy)
        .unwrap();
    selector.roundtrip().unwrap();
    assert!(last_selection(&mut paster, paster_device).is_none());
}

#[test]
fn only_the_selecting_connection_gets_the_gpui_primary_source_marker() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let mut shell = compositor.shell();
    let (manager, app_device) = device(&mut app);
    let (_, shell_device) = device(&mut shell);
    app.open_toplevel("app", "test.app", (300, 200), 0xffff_0000).unwrap();
    shell
        .open_toplevel("shell", "test.shell", (300, 200), 0xffff_ffff)
        .unwrap();
    let types = [
        "text/plain",
        "application/x-gpui-0123456789abcdef0123456789abcdef-fedcba9876543210fedcba9876543210",
    ];
    let selected = select_types(&mut app, manager, app_device, &types, 0);
    let (offer, offered) = last_selection(&mut shell, shell_device).unwrap();
    let (_read, write) = std::io::pipe().unwrap();
    shell
        .request(
            offer,
            zwp_primary_selection_offer_v1::Request::Receive {
                mime_type: types[1].into(),
                fd: write.into(),
            },
        )
        .unwrap();
    shell.roundtrip().unwrap();
    app.roundtrip().unwrap();
    assert!(app.take_event(selected, "send").is_none());
    assert_eq!(offered, ["text/plain"]);
    compositor.click(60, 60);
    let (_, own) = last_selection(&mut app, app_device).unwrap();
    assert_eq!(own, types);
}

#[test]
fn the_shell_and_an_app_share_one_primary_selection_both_ways() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let mut shell = compositor.shell();
    let (app_manager, app_device) = device(&mut app);
    let (shell_manager, shell_device) = device(&mut shell);
    app.open_toplevel("app", "test.app", (300, 200), 0xffff_0000).unwrap();
    shell
        .open_toplevel("shell", "test.shell", (300, 200), 0xffff_ffff)
        .unwrap();

    let from_app = select(&mut app, app_manager, app_device, "text/plain");
    let (_, mime_types) = last_selection(&mut shell, shell_device).expect("the shell is offered it");
    assert_eq!(mime_types, ["text/plain"]);

    select(&mut shell, shell_manager, shell_device, "text/html");
    app.roundtrip().unwrap();
    assert!(
        app.take_event(from_app, "cancelled").is_some(),
        "the app's selection was not replaced"
    );
    compositor.click(60, 60);
    let (_, mime_types) = last_selection(&mut app, app_device).expect("the app is offered it");
    assert_eq!(mime_types, ["text/html"]);
}
