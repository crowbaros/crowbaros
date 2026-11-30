//! GPUI's prepared source, and each app's lockfile, keep what
//! `patches/gpui-0.2.2-builds-without-warnings.patch` did (see
//! `patches/README.md`). Without it, each build of GPUI prints three
//! warnings and a fourth about `proc-macro-error2`, and two of the four name
//! code a later Rust will refuse to build.

use std::{
    fs,
    path::{Path, PathBuf},
};

fn shell() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Rust chose `f32` for these two literals by a fallback it is phasing out
/// (rust-lang/rust#154024).
#[test]
fn the_grid_columns_float_literals_say_they_are_f32() {
    let taffy = read(&shell().join("gpui-source/src/taffy.rs"));
    assert!(taffy.contains("minmax(length(0.0_f32), fr(1.0_f32))"));
    assert!(!taffy.contains("minmax(length(0.0), fr(1.0))"));
}

/// Only the X11, macOS, and Windows backends call `selected_text_range`, so
/// a build for Wayland alone warned that it is never used.
#[test]
fn the_method_wayland_does_not_call_is_marked_unused_without_x11() {
    let platform = read(&shell().join("gpui-source/src/platform.rs"));
    let (before, _) = platform
        .split_once("    fn selected_text_range(&mut self, ignore_disabled_input: bool)")
        .expect("PlatformInputHandler::selected_text_range is in src/platform.rs");
    assert!(
        before
            .trim_end()
            .ends_with("not(feature = \"x11\")\n        ),\n        allow(dead_code)\n    )]"),
        "selected_text_range has no allow(dead_code) for a build without X11"
    );
}

/// `proc-macro-error2` 2.0.1, the newest there is, re-exports a private
/// crate (rust-lang/rust#127909). Only the macro of `stacksafe` before 1.0.2
/// used it.
#[test]
fn no_app_builds_proc_macro_error2() {
    for app in ["Cargo.lock", "../files/Cargo.lock", "../studio-settings/Cargo.lock"] {
        let lock = read(&shell().join(app));
        assert!(
            !lock.contains("name = \"proc-macro-error2\""),
            "{app} names proc-macro-error2"
        );
        assert!(
            lock.contains("name = \"stacksafe-macro\""),
            "{app} names no stacksafe-macro: is this still GPUI's lockfile?"
        );
    }
}

/// The behavior tests use the same selector as Wayland's actual offer/send
/// paths. A helper left disconnected would pass while image copy stayed broken.
#[test]
fn wayland_image_clipboard_routes_offers_and_transfers_through_the_tested_selector() {
    let client = read(&shell().join("gpui-source/src/platform/linux/wayland/client.rs"));
    let write = client
        .split_once("    fn write_to_clipboard(")
        .unwrap()
        .1
        .split_once("    fn read_from_primary(")
        .unwrap()
        .0;
    assert!(write.contains("for mime_type in state.clipboard.mime_types()"));
    assert!(write.contains("data_source.offer(state.clipboard.self_mime())"));
    let clipboard = read(&shell().join("gpui-source/src/platform/linux/wayland/clipboard.rs"));
    assert!(clipboard.contains("data::mime_types(contents.entries())"));
    assert!(clipboard.contains("data::bytes_for_mime(contents.entries(), &mime_type, &self.self_mime)"));
    assert!(clipboard.contains("self.send_internal(fd, bytes)"));
}

/// Source is optional in the Wayland protocol. Axis + Frame must reach the
/// tested selector, and both representations must be consumed once per frame.
#[test]
fn wayland_axis_frames_do_not_require_an_axis_source() {
    let client = read(&shell().join("gpui-source/src/platform/linux/wayland/client.rs"));
    assert!(!client.contains("axis_source: AxisSource"));
    let axis = client
        .split_once("            wl_pointer::Event::Axis {")
        .unwrap()
        .1
        .split_once("            wl_pointer::Event::AxisDiscrete {")
        .unwrap()
        .0;
    assert!(axis.contains(".continuous_scroll_delta"));
    assert!(
        !axis.contains("return;"),
        "bare Axis must not be dropped based on a source"
    );
    let frame = client
        .split_once("            wl_pointer::Event::Frame => {")
        .unwrap()
        .1
        .split_once("            _ => {}")
        .unwrap()
        .0;
    assert!(frame.contains("state.continuous_scroll_delta.take()"));
    assert!(frame.contains("state.discrete_scroll_delta.take()"));
    assert!(frame.contains("scroll_delta(continuous, discrete)"));
    assert_eq!(frame.matches("PlatformInput::ScrollWheel").count(), 1);
}

/// `patches/gpui-0.2.2-path-words.patch`: a slash is part of a word where
/// GPUI wraps a line, so a short path is not split at one.
#[test]
fn a_slash_is_part_of_a_word_where_a_line_wraps() {
    let wrapper = read(&shell().join("gpui-source/src/text_system/line_wrapper.rs"));
    let (_, is_word_char) = wrapper
        .split_once("pub(crate) fn is_word_char(c: char) -> bool {")
        .expect("LineWrapper::is_word_char is in src/text_system/line_wrapper.rs");
    let (body, _) = is_word_char.split_once("\n    }\n").expect("is_word_char ends");
    assert!(body.contains("c == '/' ||"), "a slash is not a word character");
    // The layout that draws wrapped text asks the same question.
    let layout = read(&shell().join("gpui-source/src/text_system/line_layout.rs"));
    assert!(layout.contains("LineWrapper::is_word_char(ch)"));
}

/// `patches/gpui-0.2.2-run-backgrounds.patch`: the background of a run of
/// text is as tall as the line's letters, so code in a sentence that wraps
/// shows as one piece on each line and not as one block.
#[test]
fn a_runs_background_is_as_tall_as_its_letters() {
    let line = read(&shell().join("gpui-source/src/text_system/line.rs"));
    let (_, background) = line
        .split_once("fn run_background(")
        .expect("run_background is in src/text_system/line.rs");
    let (body, _) = background.split_once("\n}\n").expect("run_background ends");
    assert!(body.contains("(layout.ascent + layout.descent).min(line_height)"));
    assert!(body.contains("origin.y + above"));
    // Every background a line paints goes through it: none is the line's own height.
    let (_, painter) = line
        .split_once("fn paint_line_background(")
        .expect("paint_line_background is in src/text_system/line.rs");
    let (painter, _) = painter.split_once("fn run_background(").unwrap();
    assert_eq!(painter.matches("window.paint_quad(run_background(").count(), 3);
    assert_eq!(painter.matches("window.paint_quad(").count(), 3);
}
