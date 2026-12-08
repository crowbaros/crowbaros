//! Exercise the exact payload selector used by our maintained Wayland patch.
//! GPUI's own full test harness is unnecessary for MIME and byte transport rules.
use gpui::{ClipboardEntry, ClipboardItem};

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
