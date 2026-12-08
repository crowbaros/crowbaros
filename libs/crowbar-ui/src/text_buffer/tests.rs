// SPDX-License-Identifier: MIT AND Apache-2.0

use super::*;

#[test]
fn masked_input_maps_display_offsets_across_multibyte_utf8() {
    let mut input = TextBuffer::new_masked("Passphrase", 63);
    assert!(input.replace_text_in_range(None, "aé🙂z"));
    assert_eq!(input.text(), "aé🙂z");
    assert_eq!(input.display_text(), "••••");

    assert_eq!(input.content_to_display_offset(0), 0);
    assert_eq!(input.content_to_display_offset(1), 3);
    assert_eq!(input.content_to_display_offset(3), 6);
    assert_eq!(input.content_to_display_offset(7), 9);
    assert_eq!(input.content_to_display_offset(8), 12);

    assert_eq!(input.display_to_content_offset(0), 0);
    assert_eq!(input.display_to_content_offset(3), 1);
    assert_eq!(input.display_to_content_offset(6), 3);
    assert_eq!(input.display_to_content_offset(9), 7);
    assert_eq!(input.display_to_content_offset(12), 8);

    input.set_masked(false);
    assert_eq!(input.display_text(), "aé🙂z");
    assert_eq!(input.content_to_display_offset(7), 7);
    assert_eq!(input.display_to_content_offset(7), 7);
}

#[test]
fn masked_input_supports_paste_selection_and_blocks_copy_while_masked() {
    let mut input = TextBuffer::new_masked("Type passphrase…", 63);
    assert!(input.paste_text("hunter2\r\n"));
    assert_eq!(input.text(), "hunter2");

    input.select_all();
    assert_eq!(input.copy_selection(), None);
    assert_eq!(input.cut_selection(), None);

    assert!(input.paste_text("secret-pass"));
    assert_eq!(input.text(), "secret-pass");

    input.home();
    input.right();
    input.select_right();
    assert!(input.backspace());
    assert_eq!(input.text(), "scret-pass");

    input.set_masked(false);
    input.select_all();
    assert_eq!(input.copy_selection(), None);
    assert_eq!(input.cut_selection(), None);
    assert!(input.paste_text("new\nkey"));
    assert_eq!(input.text(), "newkey");

    let mut plain = TextBuffer::new("Search", 64);
    assert!(plain.paste_text("hello\nworld"));
    assert_eq!(plain.text(), "hello world");
    plain.select_all();
    assert_eq!(plain.copy_selection().as_deref(), Some("hello world"));
    assert_eq!(plain.cut_selection().as_deref(), Some("hello world"));
    assert!(plain.is_empty());
}

#[test]
fn enforces_max_len_and_ime_marked_composition() {
    let mut input = TextBuffer::new_masked("Passphrase", 8);
    assert!(input.replace_and_mark_text_in_range(None, "abc", None));
    assert!(input.is_composing());
    assert_eq!(input.marked_display_range(), Some(0..9));

    assert!(input.replace_text_in_range(None, "1234"));
    assert!(!input.is_composing());
    assert_eq!(input.text(), "1234");

    assert!(!input.paste_text("56789"));
    assert_eq!(input.text(), "1234");
    assert!(input.paste_text("5678"));
    assert_eq!(input.text(), "12345678");

    let mut ime = TextBuffer::new_masked("Passphrase", 6);
    assert!(ime.replace_text_in_range(None, "abcd"));
    assert!(ime.replace_and_mark_text_in_range(None, "ef", None));
    assert!(ime.is_composing());
    assert!(ime.replace_text_in_range(None, "efgh"));
    assert!(!ime.is_composing());
    assert_eq!(ime.text(), "abcd");
    assert_eq!(ime.selected_range(), 4..4);

    assert!(ime.replace_and_mark_text_in_range(Some(2..4), "xy", None));
    assert!(ime.is_composing());
    ime.move_to(0);
    assert!(!ime.is_composing());

    assert_eq!(input.take_text(), "12345678");
    assert!(input.is_empty());
}

#[test]
fn filters_control_characters_and_preserves_selection_on_noop_input() {
    let mut input = TextBuffer::new_masked("Passphrase", 63);
    assert!(!input.replace_text_in_range(None, "\x00\x1b\t\n"));
    assert!(input.is_empty());

    assert!(input.replace_text_in_range(None, "ab\tcd\x07"));
    assert_eq!(input.text(), "abcd");

    input.select_all();
    assert!(!input.replace_text_in_range(None, "\t\r\n\x1b"));
    assert_eq!(input.text(), "abcd");
    assert!(!input.paste_text("\r\n\n"));
    assert_eq!(input.text(), "abcd");

    input.end();
    assert!(input.replace_and_mark_text_in_range(None, "e\nf", None));
    assert_eq!(input.text(), "abcdef");

    input.set_text("top\nsecret\x07");
    assert_eq!(input.text(), "topsecret");
    let dbg = format!("{input:?}");
    assert!(!dbg.contains("topsecret"));
    assert!(dbg.contains("<redacted>"));
}

#[test]
fn multiline_buffer_preserves_newlines_and_truncates_at_utf8_boundaries() {
    let mut buf = TextBuffer::new_multiline("Message", 10);
    assert!(buf.paste_text("ab\r\ncd"));
    assert_eq!(buf.text(), "ab\ncd");
    assert!(buf.insert_newline());
    assert_eq!(buf.text(), "ab\ncd\n");

    assert!(buf.paste_text("ééé"));
    assert_eq!(buf.text(), "ab\ncd\néé");
    assert_eq!(buf.text().len(), 10);

    assert!(!buf.replace_text_in_range(None, "x"));
    assert_eq!(buf.text(), "ab\ncd\néé");

    let mut emoji = TextBuffer::new_multiline("Msg", 64);
    emoji.set_text("a🌱b");
    assert_eq!(emoji.offset_to_utf16(1), 1);
    assert_eq!(emoji.offset_to_utf16(5), 3);
    assert_eq!(emoji.offset_from_utf16(3), 5);
}

#[test]
fn multiline_preserves_tabs_selection_on_zero_fit_and_ime_mark_across_navigation() {
    let mut tabs = TextBuffer::new_multiline("Message", 64);
    assert!(tabs.paste_text("fn main() {\r\n\tprintln!(\"hi\");\x07\n}"));
    assert_eq!(tabs.text(), "fn main() {\n\tprintln!(\"hi\");\n}");
    tabs.set_text("\tindented\tline");
    assert_eq!(tabs.text(), "\tindented\tline");

    let mut bounded = TextBuffer::new_multiline("Message", 4);
    bounded.set_text_selected("abcd", 3..4);
    assert!(!bounded.replace_text_in_range(None, "é"));
    assert_eq!(bounded.text(), "abcd");
    assert_eq!(bounded.selected_range(), 3..4);

    let mut ime = TextBuffer::new_multiline("Message", 64);
    ime.set_text("hi ");
    assert!(ime.replace_and_mark_text_in_range(None, "nihon", None));
    assert_eq!(ime.marked_range(), Some(3..8));
    ime.move_to(0);
    assert_eq!(ime.marked_range(), Some(3..8));
    ime.select_to(2);
    assert_eq!(ime.marked_range(), Some(3..8));
    ime.select_all();
    assert_eq!(ime.marked_range(), Some(3..8));
    assert!(ime.replace_text_in_range(None, "日本"));
    assert_eq!(ime.text(), "hi 日本");
    assert!(!ime.is_composing());

    let mut full_ime = TextBuffer::new_multiline("Message", 4);
    full_ime.set_text("abc");
    assert!(full_ime.replace_and_mark_text_in_range(None, "d", None));
    assert_eq!(full_ime.marked_range(), Some(3..4));
    assert!(!full_ime.replace_text_in_range(None, "é"));
    assert_eq!(full_ime.text(), "abcd");
    assert_eq!(full_ime.marked_range(), Some(3..4));

    let mut del_ime = TextBuffer::new_multiline("Message", 64);
    del_ime.set_text("hi ");
    assert!(del_ime.replace_and_mark_text_in_range(None, "pre", None));
    assert!(del_ime.delete());
    assert_eq!(del_ime.text(), "hi ");
    assert!(!del_ime.is_composing());

    assert!(del_ime.replace_and_mark_text_in_range(None, "pre", None));
    del_ime.move_to(0);
    assert!(del_ime.backspace());
    assert_eq!(del_ime.text(), "hi ");
    assert!(!del_ime.is_composing());
}

#[test]
fn set_text_selected_clamps_ranges_to_char_boundaries() {
    let mut buf = TextBuffer::new("Rename", 128);
    buf.set_text_selected("café.txt", 0..4);
    assert_eq!(buf.selected_range(), 0..3);
    buf.set_text_selected("report.pdf", 0..6);
    assert_eq!(buf.selected_range(), 0..6);
    assert_eq!(buf.copy_selection().as_deref(), Some("report"));
}
