//! The dispatch our maintained Wayland patch gives GPUI's event loop, on a real connection whose
//! other end answers as a compositor does when a client breaks a protocol's rules.
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use wayland_client::{Connection, delegate_noop, protocol::wl_callback::WlCallback};

#[path = "../../../../third_party/gpui/gpui-source/gpui_linux/src/linux/wayland/dispatch.rs"]
#[rustfmt::skip] // Generated dependency source keeps GPUI's formatting.
mod dispatch;

struct Client;
delegate_noop!(Client: ignore WlCallback);

const DISPLAY: u32 = 1;
const REFUSED: u32 = 2;

fn protocol_error() -> Vec<u8> {
    let message = u32::from_ne_bytes(*b"bad\0");
    [DISPLAY, 24 << 16, REFUSED, 0, 4, message]
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect()
}

#[test]
fn a_protocol_error_ends_the_event_loop() {
    let (ours, mut compositor) = UnixStream::pair().unwrap();
    let connection = Connection::from_socket(ours).unwrap();
    let ended = connection.clone();
    let queue = connection.new_event_queue::<Client>();
    connection.display().sync(&queue.handle(), ());

    let mut events = EventLoop::<()>::try_new().unwrap();
    let mut client = Client;
    events
        .handle()
        .insert_source(WaylandSource::new(connection.clone(), queue), move |(), queue, ()| {
            dispatch::dispatch_pending(&connection, queue, &mut client)
        })
        .unwrap();
    events.dispatch(Some(Duration::ZERO), &mut ()).unwrap();

    compositor.read_exact(&mut [0; 12]).unwrap();
    compositor.write_all(&protocol_error()).unwrap();
    drop(compositor);

    let started = Instant::now();
    while events.dispatch(Some(Duration::from_millis(10)), &mut ()).is_ok() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the event loop still turns with no connection"
        );
    }
    assert_eq!(ended.protocol_error().unwrap().object_id, REFUSED);
}
