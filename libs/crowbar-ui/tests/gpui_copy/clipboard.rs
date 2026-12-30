//! Exercise the exact payload selector used by our maintained Wayland patch.
//! GPUI's own full test harness is unnecessary for MIME and byte transport rules.
use std::{cell::RefCell, io::Read, os::unix::net::UnixStream, rc::Rc, time::Duration};

use calloop::EventLoop;
use gpui::{ClipboardEntry, ClipboardItem, Image, ImageFormat};
use gpui_linux::clipboard::{Clipboard, DataOffer, MAX_LIVE_SOURCES, ReceiveData, clipboard_writer, selection_serial};
use wayland_client::{Connection, Proxy};

#[path = "../../../../third_party/gpui/gpui-source/gpui_linux/src/linux/wayland/clipboard/data.rs"]
#[rustfmt::skip] // Generated dependency source keeps GPUI's formatting.
mod clipboard_data;

#[test]
fn file_offers_expose_the_requested_representation_without_becoming_plain_text() {
    let uris = b"file:///tmp/one%20two\r\n";
    let cut = b"cut\nfile:///tmp/one%20two";
    let item = ClipboardItem {
        entries: vec![
            ClipboardEntry::Mime("text/uri-list", uris.to_vec()),
            ClipboardEntry::Mime("x-special/gnome-copied-files", cut.to_vec()),
        ],
    };
    assert_eq!(
        clipboard_data::mime_types(item.entries()),
        ["text/uri-list", "x-special/gnome-copied-files"]
    );
    let bytes = |mime| clipboard_data::bytes_for_mime(item.entries(), mime, "pid/test");
    assert_eq!(bytes("text/uri-list").as_deref(), Some(&uris[..]));
    assert_eq!(bytes("x-special/gnome-copied-files").as_deref(), Some(&cut[..]));
    assert_eq!(bytes("text/plain"), None);
}

#[derive(Clone)]
struct Offer {
    marker: String,
    types: Vec<String>,
    primary: bool,
}

struct Seat {
    clipboard: Clipboard,
    connection: Connection,
    events: EventLoop<'static, ()>,
    _peer: UnixStream,
}

impl Seat {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let (client, peer) = UnixStream::pair()?;
        let connection = Connection::from_socket(client)?;
        let events = EventLoop::try_new()?;
        Ok(Self {
            clipboard: Clipboard::new(connection.clone(), events.handle()),
            connection,
            events,
            _peer: peer,
        })
    }

    fn copy(&mut self, item: ClipboardItem) -> Offer {
        self.copy_with_data(item, None)
    }

    fn copy_with_data(&mut self, item: ClipboardItem, data: Option<Rc<dyn std::any::Any>>) -> Offer {
        let marker = self
            .clipboard
            .set(item, data)
            .unwrap_or_else(|| panic!("clipboard refused the copy"));
        let types = self
            .clipboard
            .mime_types(&marker)
            .into_iter()
            .map(str::to_owned)
            .collect();
        Offer {
            marker,
            types,
            primary: false,
        }
    }

    fn primary(&mut self, text: &str) -> Offer {
        let marker = self
            .clipboard
            .set_primary(ClipboardItem::new_string(text.to_owned()))
            .unwrap_or_else(|| panic!("primary selection refused the copy"));
        let types = clipboard_data::TEXT_MIME_TYPES.map(str::to_owned).into();
        Offer {
            marker,
            types,
            primary: true,
        }
    }

    fn data_offer<T: Proxy + ReceiveData>(&self, source: &Offer) -> DataOffer<T> {
        let mut offer = DataOffer::new(T::inert(self.connection.backend().downgrade()));
        for mime in &source.types {
            offer.add_mime_type(mime.clone());
        }
        offer.add_mime_type(source.marker.clone());
        offer
    }

    fn select(&mut self, source: &Offer) {
        if source.primary {
            self.clipboard.set_primary_offer(Some(self.data_offer(source)));
        } else {
            self.clipboard.set_offer(Some(self.data_offer(source)));
        }
    }

    fn request(&self, source: &Offer, mime: &str) -> UnixStream {
        let (reader, writer) =
            UnixStream::pair().unwrap_or_else(|e| panic!("opening the transfer socket failed with {e}"));
        if source.primary {
            self.clipboard
                .send_primary(&source.marker, mime.to_owned(), writer.into());
        } else {
            self.clipboard.send(&source.marker, mime.to_owned(), writer.into());
        }
        reader
    }

    fn finish(&mut self, reader: UnixStream) -> Vec<u8> {
        self.events
            .dispatch(Duration::ZERO, &mut ())
            .unwrap_or_else(|e| panic!("dispatching the clipboard send failed with {e}"));
        reader
            .set_nonblocking(true)
            .unwrap_or_else(|e| panic!("setting nonblocking reads failed with {e}"));
        contents(reader)
    }

    fn receive(&mut self, source: &Offer, mime: &str) -> Vec<u8> {
        let reader = self.request(source, mime);
        self.finish(reader)
    }

    fn open(&self, mime: &str) -> Vec<u8> {
        let (owned, reader) = self
            .clipboard
            .open_clipboard_mime(mime)
            .unwrap_or_else(|| panic!("no stream for {mime}"));
        assert!(owned);
        contents(reader)
    }
}

fn contents(mut reader: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .unwrap_or_else(|e| panic!("clipboard transfer failed with {e}"));
    bytes
}

fn file(name: &str) -> ClipboardItem {
    ClipboardItem {
        entries: vec![
            ClipboardEntry::Mime("text/uri-list", format!("file:///{name}\r\n").into_bytes()),
            ClipboardEntry::Mime(
                "x-special/gnome-copied-files",
                format!("cut\nfile:///{name}").into_bytes(),
            ),
        ],
    }
}

#[test]
fn clipboard_and_primary_markers_match_the_shape_fulcrum_keeps_private() {
    let mut seat = Seat::new().unwrap();
    let offers = [
        seat.copy(file("one")),
        seat.copy(file("one")),
        seat.primary("one"),
        Seat::new().unwrap().copy(file("one")),
    ];
    let [first, second, primary, other] = offers.each_ref().map(|offer| {
        let marker = offer.marker.strip_prefix("application/x-gpui-").unwrap();
        let (connection, source) = marker.split_once('-').unwrap();
        for part in [connection, source] {
            assert_eq!(part.len(), 32);
            assert!(part.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')));
        }
        (connection, source)
    });
    assert_eq!(first.0, second.0);
    assert_eq!(first.0, primary.0);
    assert_ne!(first.0, other.0);
    assert_ne!(first.1, second.1);
    assert_ne!(first.1, primary.1);
}

#[test]
fn live_sources_send_their_own_bytes_in_either_order() {
    for [first, second] in [["one", "two"], ["two", "one"]] {
        let mut seat = Seat::new().unwrap();
        let a = seat.copy(file(first));
        let b = seat.copy(file(second));
        for (source, name) in [(&a, first), (&b, second)] {
            assert_eq!(
                seat.receive(source, "text/uri-list"),
                format!("file:///{name}\r\n").as_bytes()
            );
        }
    }
}

#[test]
fn restored_file_offers_open_their_own_streams_in_either_order() {
    for [first, second] in [["one", "two"], ["two", "one"]] {
        let mut seat = Seat::new().unwrap();
        let a = seat.copy(file(first));
        let b = seat.copy(file(second));
        for (source, name) in [(&a, first), (&b, second)] {
            seat.select(source);
            assert_eq!(
                seat.open("x-special/gnome-copied-files"),
                format!("cut\nfile:///{name}").as_bytes()
            );
            assert_eq!(seat.clipboard.read(), Some(file(name)));
        }
    }
}

#[test]
fn a_later_image_does_not_replace_text_or_its_metadata() {
    let mut seat = Seat::new().unwrap();
    let text = ClipboardItem::new_string_with_metadata("one".into(), "private".into());
    let original = seat.copy(text.clone());
    let image = ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, vec![0, 1, 255]));
    let next = seat.copy(image.clone());
    seat.select(&original);
    assert_eq!(seat.clipboard.read(), Some(text));
    assert_eq!(
        seat.clipboard.offer_mime_types(),
        ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
    );
    assert!(seat.clipboard.open_clipboard_mime("image/png").is_none());
    assert!(seat.receive(&original, "image/png").is_empty());
    assert_eq!(seat.receive(&original, "UTF8_STRING"), b"one");
    assert_eq!(seat.open("text/plain"), b"one");
    seat.select(&next);
    assert_eq!(seat.clipboard.read(), Some(image));
    assert_eq!(seat.clipboard.offer_mime_types(), ["image/png"]);
    assert_eq!(seat.receive(&next, "image/png"), [0, 1, 255]);
    assert_eq!(seat.open("image/png"), [0, 1, 255]);
    assert!(seat.clipboard.open_clipboard_mime("text/plain").is_none());
}

#[test]
fn primary_selection_also_preserves_two_sources() {
    let mut seat = Seat::new().unwrap();
    let first = seat.primary("one");
    let second = seat.primary("two");
    let ordinary = seat.copy("third".to_owned().into());
    seat.select(&ordinary);
    for (source, text) in [(&first, "one"), (&second, "two")] {
        seat.select(source);
        assert_eq!(seat.clipboard.read_primary().unwrap().text().as_deref(), Some(text));
        assert_eq!(seat.receive(source, "text/plain"), text.as_bytes());
    }
    seat.clipboard.cancel_primary(&first.marker);
    assert!(seat.receive(&first, "text/plain").is_empty());
    assert_eq!(seat.clipboard.read_primary().unwrap().text().as_deref(), Some("two"));
    seat.clipboard.cancel_primary(&second.marker);
    assert!(seat.clipboard.read_primary().is_none());
    assert_eq!(seat.open("text/plain"), b"third");
}

#[test]
fn cancellation_releases_only_the_named_source_and_never_retargets_a_stream() {
    let mut seat = Seat::new().unwrap();
    let original = seat.copy(file("original"));
    let next = seat.copy(file("next"));
    seat.select(&original);
    let (_, stream) = seat.clipboard.open_clipboard_mime("text/uri-list").unwrap();
    let pending = seat.request(&original, "text/uri-list");
    seat.clipboard.cancel(&original.marker);
    assert!(seat.clipboard.read().is_none());
    seat.select(&original);
    assert!(seat.clipboard.read().is_none());
    assert!(seat.clipboard.offer_mime_types().is_empty());
    assert!(seat.clipboard.open_clipboard_mime("text/uri-list").is_none());
    assert!(seat.receive(&original, "text/uri-list").is_empty());
    seat.select(&next);
    seat.clipboard.cancel(&original.marker);
    assert_eq!(seat.open("text/uri-list"), b"file:///next\r\n");
    assert_eq!(contents(stream), b"file:///original\r\n");
    assert_eq!(seat.finish(pending), b"file:///original\r\n");
}

#[test]
fn no_live_source_is_evicted_when_cancellations_are_missing() {
    let mut seat = Seat::new().unwrap();
    let first = seat.copy(file("first"));
    let primary = seat.primary("primary");
    for i in 1..MAX_LIVE_SOURCES {
        seat.copy(file(&i.to_string()));
        seat.primary(&i.to_string());
    }
    assert!(seat.clipboard.set(file("extra"), None).is_none());
    assert!(seat.clipboard.set_primary("extra".to_owned().into()).is_none());
    assert_eq!(seat.receive(&first, "text/uri-list"), b"file:///first\r\n");
    assert_eq!(seat.receive(&primary, "text/plain"), b"primary");
    seat.clipboard.cancel(&first.marker);
    seat.clipboard.cancel_primary(&primary.marker);
    let last = seat.copy(file("last"));
    let other = seat.primary("other");
    assert_eq!(seat.receive(&last, "text/uri-list"), b"file:///last\r\n");
    assert_eq!(seat.receive(&other, "text/plain"), b"other");
}

#[test]
fn wrong_or_ambiguous_markers_do_not_choose_a_local_item() {
    let mut seat = Seat::new().unwrap();
    let first = seat.copy(file("one"));
    let next = seat.copy(file("two"));
    let primary = seat.primary("three");
    let mut multiple = first.clone();
    multiple.types.push(next.marker.clone());
    let mut wrong_kind = primary.clone();
    wrong_kind.primary = false;
    let mut wrong_formats = first.clone();
    wrong_formats.types = vec!["image/png".into()];
    for invalid in [&multiple, &wrong_kind, &wrong_formats] {
        seat.select(invalid);
        assert!(seat.clipboard.read().is_none());
        assert!(seat.clipboard.offer_mime_types().is_empty());
        assert!(seat.clipboard.open_clipboard_mime("text/uri-list").is_none());
    }
    let foreign = Seat::new().unwrap().copy(file("foreign"));
    seat.select(&foreign);
    assert!(!seat.clipboard.open_clipboard_mime("text/uri-list").unwrap().0);
}

#[test]
fn explicit_mime_bytes_survive_other_text_aliases() {
    let mut seat = Seat::new().unwrap();
    let item = ClipboardItem::from(ClipboardEntry::Mime("text/plain", vec![0, 255, 4]));
    let original = seat.copy(item.clone());
    seat.copy("other".to_string().into());
    seat.select(&original);
    assert_eq!(seat.clipboard.read(), Some(item));
    assert_eq!(seat.receive(&original, "text/plain"), [0, 255, 4]);
    assert_eq!(seat.open("text/plain"), [0, 255, 4]);
    assert!(seat.clipboard.open_clipboard_mime("UTF8_STRING").is_none());
}

#[test]
fn an_async_copy_uses_only_the_input_that_started_it() {
    #[derive(Default)]
    struct Client {
        tree: Option<u32>,
        press: Option<u32>,
        sent: Vec<(u32, ClipboardItem)>,
    }

    let client = Rc::new(RefCell::new(Client::default()));
    let write = || {
        clipboard_writer(
            &client,
            |state| selection_serial(state.tree, state.press.is_some(), state.press),
            |state, serial, item| {
                state.sent.push((serial, item));
                true
            },
        )
    };

    let absent = write();
    client.borrow_mut().tree = Some(11);
    let fresh = write();
    client.borrow_mut().tree = None;
    let image = ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, vec![9, 8, 7]));
    assert!(fresh(image.clone()));
    client.borrow_mut().press = Some(22);
    let person = write();
    client.borrow_mut().tree = Some(33);
    let agent = write();
    assert!(person(file("one")));
    client.borrow_mut().tree = None;
    client.borrow_mut().press = Some(44);
    assert!(agent(file("two")));
    assert!(!absent(file("none")));
    assert_eq!(
        client.borrow().sent,
        [(11, image), (22, file("one")), (33, file("two"))]
    );
    let disconnected = write();
    drop(client);
    assert!(!disconnected(file("closed")));
}

#[gpui::test]
fn an_app_can_finish_a_copy_after_encoding_on_a_worker(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let write = cx.clipboard_writer();
        let encoded = cx.background_executor().spawn(async { vec![0, 5, 255] });
        cx.spawn(async move |_| {
            let image = Image::from_bytes(ImageFormat::Png, encoded.await);
            assert!(write(ClipboardItem::new_image(&image)));
        })
        .detach();
    });
    cx.run_until_parked();
    let expected = Image::from_bytes(ImageFormat::Png, vec![0, 5, 255]);
    assert_eq!(cx.read_from_clipboard(), Some(ClipboardItem::new_image(&expected)));
}

#[test]
fn only_the_offered_source_returns_its_private_state_until_cancelled() {
    let mut seat = Seat::new().unwrap();
    let state = Rc::new("private");
    let weak = Rc::downgrade(&state);
    let changes = Rc::new(std::cell::Cell::new(0));
    let observed = changes.clone();
    seat.clipboard
        .on_change(Box::new(move || observed.set(observed.get() + 1)));
    let a = seat.copy_with_data(file("same"), Some(state));
    let b = seat.copy(file("same"));
    assert_eq!(a.types, b.types);
    assert!(seat.clipboard.local_data().is_none());
    seat.select(&a);
    let data = seat.clipboard.local_data().unwrap().downcast::<&str>().unwrap();
    assert!(Rc::ptr_eq(&data, &weak.upgrade().unwrap()));
    drop(data);
    seat.select(&b);
    assert!(seat.clipboard.local_data().is_none());
    seat.select(&Seat::new().unwrap().copy(file("same")));
    assert!(seat.clipboard.local_data().is_none());
    seat.select(&a);
    assert!(seat.clipboard.local_data().is_some());
    seat.clipboard.cancel(&a.marker);
    assert!(seat.clipboard.local_data().is_none());
    assert!(weak.upgrade().is_none());
    assert_eq!(changes.get(), 5);
}
