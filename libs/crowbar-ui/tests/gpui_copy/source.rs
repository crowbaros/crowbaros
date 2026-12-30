//! Our copy of GPUI keeps each patch `third_party/gpui/patches/README.md` lists. Each test
//! reads the prepared source, `third_party/gpui/gpui-source/`, for what one patch does, so a
//! move of the copy that drops a patch fails here and not on the desktop.

use std::{
    fs,
    path::{Path, PathBuf},
};

fn library() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn source(path: &str) -> String {
    read(&library().join("../../third_party/gpui/gpui-source").join(path))
}

#[test]
fn a_tree_act_supplies_a_selection_serial_only_during_dispatch() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let act = between(&client, "wire::Event::Act {", "trees.finished(");
    let start = act.find("tree_serial.replace(serial)").unwrap();
    let dispatch = act.find("handle_tree_action(").unwrap();
    let restore = act.find("tree_serial = previous").unwrap();
    assert!(start < dispatch && dispatch < restore);
    let selection = between(&client, "fn selection_serial(", "\n    }");
    assert!(selection.contains("super::clipboard::selection_serial("));
    assert!(selection.contains("self.tree_serial,"));
    assert!(selection.contains("self.serial_tracker.selection_serial()"));
    assert!(client.contains("self.write_to_clipboard_with_local_data(item, None);"));
    for kind in ["primary", "clipboard_with_local_data"] {
        let write = between(&client, &format!("fn write_to_{kind}("), "\n    }");
        assert!(write.contains("state.selection_serial()"));
    }
    let writer = between(&client, "fn clipboard_writer(", "\n    }");
    assert!(writer.contains("super::clipboard::clipboard_writer("));
    assert!(writer.contains("WaylandClientState::selection_serial,"));
    assert!(writer.contains("state.offer_clipboard(serial, item, None)"));
    assert!(source("gpui/src/app.rs").contains("self.platform.clone().clipboard_writer()"));
    assert!(source("gpui_linux/src/linux/platform.rs").contains("return connection.clipboard_writer();"));
}

/// The text between `start` and the next `end` after it.
fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, after) = text
        .split_once(start)
        .unwrap_or_else(|| panic!("{start:?} is not in the source"));
    after
        .split_once(end)
        .unwrap_or_else(|| panic!("{end:?} does not follow {start:?}"))
        .0
}

/// `proc-macro-error2` 2.0.1, the newest there is, re-exports a private
/// crate (rust-lang/rust#127909). No app of ours may build it.
#[test]
fn no_app_builds_proc_macro_error2() {
    let lock = read(&library().join("../../Cargo.lock"));
    assert!(
        !lock.contains("name = \"proc-macro-error2\""),
        "Cargo.lock names proc-macro-error2"
    );
    assert!(
        lock.contains("name = \"gpui-pre\""),
        "Cargo.lock names no gpui-pre: is this still GPUI's lockfile?"
    );
}

/// `patches/gpui-pre-0.3.15-layer-shell-stretch.patch`: an axis a layer
/// surface asked for at zero is asked for at zero again whenever its size is
/// set, so the compositor goes on stretching it after a display's mode
/// changes. Feeding the configured size back cropped the bar.
#[test]
fn a_stretched_layer_axis_is_asked_for_at_zero_again() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    assert!(window.contains("stretch_width: width == 0.0,"));
    assert!(window.contains("stretch_height: height == 0.0,"));
    let geometry = between(&window, "fn set_geometry(", "\n    }\n");
    assert!(geometry.contains("if *stretch_width { 0 } else { width as u32 }"));
    assert!(geometry.contains("if *stretch_height { 0 } else { height as u32 }"));
    assert!(
        !geometry.contains("layer_surface.set_size(width as u32, height as u32)"),
        "a layer surface's configured size is fed back as fixed"
    );
}

/// The behavior tests use the same selector as Wayland's actual offer and
/// send paths. A helper left disconnected would pass while image copy stayed
/// broken.
#[test]
fn wayland_image_clipboard_routes_offers_and_transfers_through_the_tested_selector() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let write = between(&client, "    fn offer_clipboard(", "\n    }");
    assert!(write.contains("self.clipboard.set(item, data)"));
    assert!(write.contains("DataSourceKind::Clipboard(source.clone())"));
    assert!(write.contains("for mime_type in self.clipboard.mime_types(&source)"));
    assert!(write.contains("data_source.offer(source)"));
    assert!(write.contains("device.set_selection(Some(&data_source), serial)"));
    let primary = between(&client, "    pub(crate) fn write_to_primary(", "\n    }");
    assert!(primary.contains("manager.create_source(&state.globals.qh, source.clone())"));
    assert!(primary.contains("data_source.offer(source)"));
    assert!(primary.contains("device.set_selection(Some(&data_source), serial)"));
    for suffix in ["", "_primary"] {
        assert!(client.contains(&format!("state.clipboard.send{suffix}(source, mime_type, fd);")));
        assert!(client.contains(&format!("state.clipboard.cancel{suffix}(source);")));
    }
    let clipboard = source("gpui_linux/src/linux/wayland/clipboard.rs");
    assert!(clipboard.contains("data::mime_types(contents.item.entries())"));
    assert!(clipboard.contains("data::bytes_for_mime(contents.item.entries(), &mime_type, source)"));
    assert!(clipboard.contains("self.send_bytes(fd, bytes)"));
}

/// `patches/gpui-pre-0.3.15-file-clipboard.patch`: Files reads one format of
/// the clipboard, knows when its selection changed, and starts a native drag
/// of its own.
#[test]
fn files_clipboard_and_drag_reach_the_app() {
    let app = source("gpui/src/app.rs");
    assert!(app.contains("pub fn clipboard_revision(&self) -> u64"));
    assert!(app.contains("pub fn clipboard_mime_types(&self) -> Option<Vec<String>>"));
    assert!(app.contains("pub fn open_clipboard_mime(&self, mime: &str)"));
    let window = source("gpui/src/window.rs");
    assert!(window.contains("pub fn start_external_drag(&self, payload: &crate::ExternalDragPayload)"));
    let clipboard = source("gpui_linux/src/linux/wayland/clipboard.rs");
    let set = between(
        &clipboard,
        "    pub fn set(&mut self, item: ClipboardItem, data:",
        "\n    }\n",
    );
    assert!(set.contains("self.revision += 1;"));
    let offer = between(&clipboard, "    pub fn set_offer(", "\n    }\n");
    assert!(offer.contains("self.revision += 1;"));
    let platform = source("gpui_linux/src/linux/platform.rs");
    assert!(platform.contains("self.connection.borrow().clipboard_revision()"));
    assert!(platform.contains("self.connection.borrow().open_clipboard_mime(mime)"));
    let connection = source("gpui_linux/src/linux/display_connection.rs");
    assert!(connection.contains("DisplayConnection::Wayland(connection) => connection.clipboard_revision(),"));
    assert!(connection.contains("DisplayConnection::Wayland(connection) => connection.open_clipboard_mime(mime),"));
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(client.contains("self.0.borrow().clipboard.revision"));
    assert!(client.contains("self.0.borrow().clipboard.open_clipboard_mime(mime)"));
    let open = between(
        &clipboard,
        "    pub fn open_clipboard_mime(&self, mime: &str)",
        "\n    }\n",
    );
    assert!(open.contains("data::bytes_for_mime("));
    assert!(open.contains("offer.inner.receive(mime.to_owned(), writer.as_fd());"));
}

/// Each drag keeps its own list until its source finishes. A target may read
/// a drop's list after the drop, so an earlier drag whose target reads late
/// still sends its own list, and its end leaves the drag in progress alone. A
/// drag offers Copy alone: nothing removes the files after a Move.
#[test]
fn each_drag_sends_its_own_list_and_offers_copy() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let start = between(&client, "    pub fn start_external_drag(", "\n    }\n");
    assert!(start.contains("source.set_actions(DndAction::Copy);"));
    assert!(!start.contains("DndAction::Move"));
    assert!(start.contains("state.earlier_drags.push((earlier.source, earlier.bytes));"));
    let send = between(
        &client,
        "            (DataSourceKind::Drag, wl_data_source::Event::Send { fd, .. }) => {",
        "state.clipboard.send_bytes(fd, bytes);",
    );
    assert!(send.contains(".filter(|drag| drag.source == *data_source)"));
    assert!(send.contains(".find(|(source, _)| source == data_source)"));
    let end = between(
        &client,
        "wl_data_source::Event::DndFinished | wl_data_source::Event::Cancelled,",
        "external_drag.window.handle_input(input);",
    );
    let (check, take) = end
        .split_once("state.external_drag.take()")
        .expect("the drag in progress is taken when it ends");
    assert!(check.contains(".is_none_or(|drag| drag.source != *data_source)"));
    assert!(check.contains("state.earlier_drags.retain(|(source, _)| source != data_source);"));
    // It stops there: falling through would end the drag in progress.
    assert!(check.contains("data_source.destroy();\n                    return;"));
    assert!(take.contains("external_drag.source.destroy();"));
}

/// The receiver of a clipboard or drag transfer may hand over a blocking
/// pipe. The event loop writes to it only once it is non-blocking, so a full
/// pipe waits for room and does not hold every window.
#[test]
fn transfers_never_block_the_event_loop() {
    let clipboard = source("gpui_linux/src/linux/wayland/clipboard.rs");
    let send = between(
        &clipboard,
        "    pub fn send_bytes(&self, fd: OwnedFd, bytes: Vec<u8>) {",
        "self.loop_handle",
    );
    assert!(send.contains("libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK)"));
}

/// Source is optional in the Wayland protocol. Axis + Frame must reach the
/// tested selector, and both representations must be consumed once per frame.
#[test]
fn wayland_axis_frames_do_not_require_an_axis_source() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(!client.contains("axis_source: AxisSource"));
    let axis = between(
        &client,
        "            wl_pointer::Event::Axis {",
        "            wl_pointer::Event::AxisDiscrete {",
    );
    assert!(axis.contains(".continuous_scroll_delta"));
    assert!(
        !axis.contains("return;"),
        "bare Axis must not be dropped based on a source"
    );
    let frame = between(
        &client,
        "            wl_pointer::Event::Frame => {",
        "            _ => {}",
    );
    assert!(frame.contains("state.continuous_scroll_delta.take()"));
    assert!(frame.contains("state.discrete_scroll_delta.take()"));
    assert!(frame.contains("scroll_delta(continuous, discrete)"));
    assert_eq!(frame.matches("PlatformInput::Scroll(").count(), 1);
}

#[test]
fn restore_uses_saved_bounds_only_when_the_compositor_supplies_no_size() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    assert!(window.contains("if got_unmaximized && configure.size.is_none()"));
}

#[test]
fn only_a_toplevel_draws_its_own_frame_without_a_decoration_protocol() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    let request = between(
        &window,
        "    fn request_decorations(&self, decorations: WindowDecorations) {",
        "\n    }\n",
    );
    let (_, fallback) = request
        .split_once("            None => {")
        .expect("request_decorations handles a compositor with no decoration protocol");
    assert!(fallback.contains("WaylandSurfaceState::Xdg(_) => WindowDecorations::Client"));
    assert!(fallback.contains("_ => decorations,"));
}

/// `patches/gpui-pre-0.3.15-emoji-families.patch`: a color emoji face, which
/// has no Latin `m`, is still a primary font when asked for by name.
#[test]
fn a_named_emoji_face_is_a_primary_font() {
    let fonts = source("gpui_wgpu/src/cosmic_text_system.rs");
    let guard = between(&fonts, "if font.as_swash().charmap().map('m') == 0", "{");
    assert!(guard.contains("&& !check_is_known_emoji_font(&postscript_name)"));
}

/// `patches/gpui-pre-0.3.15-fonts-again.patch`: a face given to the text system
/// again takes the place of the one before it.
#[test]
fn a_face_given_again_replaces_the_one_before_it() {
    let fonts = source("gpui_wgpu/src/cosmic_text_system.rs");
    let added = between(&fonts, "    fn add_fonts(&mut self,", "\n    }\n");
    let earlier = added.find("let earlier: Vec<_>").expect("the faces before are noted");
    let load = added.find("db.load_font_source").expect("the new faces are loaded");
    assert!(earlier < load && added[load..].contains("db.remove_face(id)"));
}

/// `patches/gpui-pre-0.3.15-run-backgrounds.patch`: the background of a run
/// of text is as tall as the line's letters, so code in a sentence that wraps
/// shows as one piece on each line and not as one block.
#[test]
fn a_runs_background_is_as_tall_as_its_letters() {
    let line = source("gpui/src/text_system/line.rs");
    let background = between(&line, "fn run_background(", "\n}\n");
    assert!(background.contains("(layout.ascent + layout.descent).min(line_height)"));
    assert!(background.contains("origin.y + above"));
    let painter = between(&line, "fn paint_line_background(", "fn run_background(");
    assert_eq!(painter.matches("window.paint_quad(run_background(").count(), 3);
    assert_eq!(painter.matches("window.paint_quad(").count(), 3);
}

/// `patches/gpui-pre-0.3.15-a11y-tree.patch`: Wayland sets AccessKit's root
/// window bounds (zed#67304) so AT-SPI `GetExtents` gives the window's size
/// instead of an invalid box, `StatefulInteractiveElement` exposes
/// `aria_disabled`, and `TestWindow` captures `TreeUpdate`s for our shared
/// tree audit test.
#[test]
fn wayland_sets_a11y_root_bounds_and_test_window_captures_tree_updates() {
    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    assert!(wayland.contains("fn sync_a11y_window_bounds("));
    assert!(wayland.contains("adapter.set_root_window_bounds(rect, rect)"));
    let init = between(&wayland, "fn a11y_init(", "fn a11y_frame(");
    assert!(init.contains("sync_a11y_window_bounds(&mut state)"));
    assert!(init.contains("accesskit_unix::Adapter::new("));
    assert!(wayland.contains("bus.update_if_active(|| update)"));
    let bounds = between(&wayland, "fn a11y_update_window_bounds(", "\n}\n");
    assert!(bounds.contains("sync_a11y_window_bounds(&mut state)"));
    let resize = between(&wayland, "pub fn set_size_and_scale(", "fn notify_resize(");
    assert!(resize.contains("sync_a11y_window_bounds(&mut state)"));
    let div = source("gpui/src/elements/div.rs");
    assert!(div.contains("fn aria_disabled("));
    assert!(div.contains("node.set_disabled()"));
    let test_window = source("gpui/src/platform/test/window.rs");
    assert!(test_window.contains("pub fn activate_a11y("));
    assert!(test_window.contains("pub fn last_a11y_tree_update("));
}

/// `patches/gpui-pre-0.3.15-a11y-scroll-clip.patch`: a node's AccessKit
/// bounds are the part of it its ancestors draw, so a control cut off by a
/// scroll view reports its visible part, and one wholly out of view is hidden
/// (zed#66730) with no bounds and no place for an action to click. `crowbar-ui`'s
/// `tree_check` tests show both through a test window.
#[test]
fn a11y_bounds_are_clipped_to_what_is_drawn() {
    let element = source("gpui/src/element.rs");
    let node = between(
        &element,
        "let mut node = accesskit::Node::new(role);",
        "window.a11y.nodes.push(",
    );
    assert!(node.contains("if bounds.is_empty() || bounds.intersects(&mask) {"));
    assert!(node.contains("let shown = bounds.intersect(&mask);"));
    assert!(node.contains("x0: (shown.origin.x.0 * scale) as f64,"));
    assert!(
        !node.contains("x0: (bounds.origin.x.0 * scale) as f64,"),
        "a node reports its unclipped bounds"
    );
    assert!(node.contains("window.a11y.node_bounds.insert(node_id, shown);"));
    assert!(node.contains("node.set_hidden();"));
    let test_window = source("gpui/src/platform/test/window.rs");
    assert!(test_window.contains("pub fn simulate_a11y_action("));
}

/// `patches/gpui-pre-0.3.15-pointer-leave.patch`: once the pointer leaves a
/// window, nothing in it is hovered and a tooltip goes, though no move off
/// the element came first (#615). `libs/crowbar-ui/tests/pointer_leave.rs`
/// drives it through GPUI's test window.
#[test]
fn nothing_is_hovered_once_the_pointer_leaves_the_window() {
    let window = source("gpui/src/window.rs");
    let hit_test = between(&window, "fn pointer_hit_test(", "\n    }\n");
    assert!(hit_test.contains("if self.pointer_left {"));
    assert!(hit_test.contains("HitTest::default()"));
    assert!(window.contains("self.mouse_hit_test = self.pointer_hit_test(&self.next_frame);"));
    assert!(window.contains("self.mouse_hit_test = self.pointer_hit_test(&self.rendered_frame);"));
    let exited = between(&window, "PlatformInput::MouseExited(mouse_exited) => {", "}");
    assert!(exited.contains("self.refresh();"));
    let placed = between(
        &window,
        "// window first, and is back with the next event that places it.",
        "\n        }\n",
    );
    assert!(placed.contains("PlatformInput::MouseExited(_) | PlatformInput::FileDrop(FileDropEvent::Exited) => {"));
    assert!(placed.contains("PlatformInput::FileDrop(_) | PlatformInput::MousePressure(_) => {}"));
    let div = source("gpui/src/elements/div.rs");
    let tooltips = between(&div, "fn register_tooltip_mouse_handlers(", "\n}\n");
    assert!(tooltips.contains("move |_: &MouseExitEvent, phase, window: &mut Window, _cx| {"));
    let prepaint = between(&div, "let check_is_hovered_during_prepaint = Rc::new({", "});");
    assert!(prepaint.contains("&& !window.pointer_left()"));
}

#[test]
fn a_layer_window_can_unmap_and_remap_without_recreating_its_surface() {
    let platform = source("gpui/src/platform.rs");
    assert!(platform.contains("fn set_layer_mapped(&self, _mapped: bool)"));
    assert!(platform.contains("fn is_layer_mapped(&self) -> bool"));

    let window = source("gpui/src/window.rs");
    assert!(window.contains("pub fn set_layer_mapped(&self, mapped: bool)"));
    assert!(window.contains("pub fn is_layer_mapped(&self) -> bool"));

    let test_window = source("gpui/src/platform/test/window.rs");
    assert!(test_window.contains("fn set_layer_mapped(&self, mapped: bool)"));
    assert!(test_window.contains("fn is_layer_mapped(&self) -> bool"));

    let wayland_client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(wayland_client.contains("window.frame_callback_fired(&callback.id(),"));

    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    let frame = between(&wayland, "pub fn frame(", "fn complete_frame(");
    assert!(frame.contains("!self.state.borrow().surface_state.is_mapped()"));
    let complete = between(&wayland, "fn complete_frame(", "pub fn frame_callback_fired(");
    assert!(complete.contains("!state.surface_state.is_mapped()"));
    let callback_fired = between(
        &wayland,
        "pub fn frame_callback_fired(",
        "pub fn scheduled_frame_fired(",
    );
    assert!(callback_fired.contains("layer.remap_sync.as_ref() == Some(callback_id)"));
    assert!(
        callback_fired.contains("state.pending_frame_callback.as_ref().map(Proxy::id).as_ref() != Some(callback_id)")
    );
    let schedule = between(&wayland, "pub fn schedule_frame(", "fn request_redraw(");
    assert!(schedule.contains("!self.state.borrow().surface_state.is_mapped()"));
    let layer_event = between(
        &wayland,
        "pub fn handle_layersurface_event(",
        "pub fn handle_popup_event(",
    );
    assert!(layer_event.contains("!state.surface_state.is_mapped()"));
    assert!(layer_event.contains("state.surface_state.is_remap_sync_pending()"));
    let draw = between(&wayland, "fn draw(&self, scene: &Scene) {", "fn schedule_frame(&self)");
    assert!(draw.contains("!state.surface_state.is_mapped()"));
    let set_mapped = between(
        &wayland,
        "fn set_layer_mapped(&self, mapped: bool) {",
        "fn is_layer_mapped(",
    );
    assert!(set_mapped.contains("layer.layer_surface.set_size("));
    assert!(set_mapped.contains(".set_anchor("));
    assert!(set_mapped.contains(".set_margin("));
    assert!(set_mapped.contains(".set_exclusive_zone("));
    assert!(set_mapped.contains(".display()\n                    .sync("));
    assert!(set_mapped.contains("state.surface.attach(None, 0, 0);"));
    assert!(set_mapped.contains("KeyboardInteractivity::None"));
    assert!(set_mapped.contains("state.surface.commit();"));
}

/// `patches/gpui-pre-0.3.15-layer-margin.patch`: a layer that is open moves.
#[test]
fn a_layer_moves_once_its_margin_is_set() {
    let window = source("gpui/src/window.rs");
    assert!(window.contains("pub fn set_layer_margin(&self, margin: (Pixels, Pixels, Pixels, Pixels))"));
    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    let set = between(&wayland, "fn set_layer_margin(", "fn layer_margin(");
    let place = |what: &str| set.find(what).unwrap_or_else(|| panic!("{what} is missing"));
    assert!(place("layer.margin = Some(margin);") < place("if layer.mapped {"));
    assert!(place(".set_margin(top, right, bottom, left);") < place("state.surface.commit();"));
}

/// `patches/gpui-pre-0.3.15-layer-keyboard.patch`: a layer that is open takes
/// the keyboard or lets go of it.
#[test]
fn a_layer_asks_for_the_keyboard_once_its_interactivity_is_set() {
    let window = source("gpui/src/window.rs");
    assert!(window.contains("pub fn set_layer_keyboard_interactivity("));
    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    let set = between(
        &wayland,
        "fn set_layer_keyboard_interactivity(",
        "fn layer_keyboard_interactivity(",
    );
    let place = |what: &str| set.find(what).unwrap_or_else(|| panic!("{what} is missing"));
    assert!(place("layer.keyboard_interactivity = keyboard;") < place("if layer.mapped {"));
    assert!(place("wayland_keyboard_interactivity(keyboard)") < place("state.surface.commit();"));
}

#[test]
fn a_hidden_wayland_cursor_waits_for_its_own_window_to_restore_it() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    let set = between(&window, "fn set_cursor_hidden(", "fn cursor_hidden(");
    assert!(set.contains("state.cursor_hidden = hidden;"));
    assert!(set.contains("sync_cursor_visibility(&self.0)"));

    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let sync = between(
        &client,
        "fn sync_cursor_visibility(",
        "fn hide_cursor_until_mouse_moves(",
    );
    assert!(sync.contains("w.ptr_eq(window)"));
    assert!(sync.contains("self.hide_cursor_until_mouse_moves();"));
    assert!(sync.contains("self.restore_cursor_after_hide();"));
    let restore = between(
        &client,
        "fn restore_cursor_after_hide(",
        "self.cursor_hidden_window.take()",
    );
    assert!(restore.contains("WaylandWindowStatePtr::cursor_hidden"));
    let enter = between(&client, "wl_pointer::Event::Enter {", "wl_pointer::Event::Leave {");
    let hidden = between(
        enter,
        "if window.cursor_hidden() {",
        "state.restore_cursor_after_hide();",
    );
    assert!(hidden.contains("state.hide_cursor_until_mouse_moves();"));
    assert!(hidden.contains("return;"));
    let motion = between(&client, "wl_pointer::Event::Motion {", "wl_pointer::Event::Button {");
    assert!(motion.contains("state.mouse_location == Some(position)"));
    assert!(motion.contains("WaylandWindowStatePtr::cursor_hidden"));
    assert!(motion.contains("window.handle_input(input);"));
}

#[test]
fn entering_a_hidden_window_discards_the_previous_cursor_shape() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let enter = between(&client, "wl_pointer::Event::Enter {", "wl_pointer::Event::Leave {");
    let hidden = between(
        enter,
        "if window.cursor_hidden() {",
        "state.hide_cursor_until_mouse_moves();",
    );
    assert!(hidden.contains("state.cursor_style = Some(CursorStyle::Arrow);"));
}

#[path = "../../../../third_party/gpui/gpui-source/gpui_linux/src/linux/wayland/hidden_cursor.rs"]
#[rustfmt::skip]
mod hidden_cursor;

#[test]
fn entering_a_hidden_window_can_be_the_only_motion_between_outputs() {
    let entered = |left, live| hidden_cursor::crossed(left, 2, (0, 100), |id| live && *id == 1);
    assert!(entered(Some((1, (1919, 100))), true));
    assert!(!entered(None, true));
    assert!(!entered(Some((1, (1919, 100))), false));
    assert!(!entered(Some((1, (0, 100))), true));
    assert!(!hidden_cursor::crossed(Some((2, (40, 50))), 2, (0, 100), |_| true));
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let enter = between(&client, "wl_pointer::Event::Enter {", "wl_pointer::Event::Leave {");
    assert!(enter.contains("state.last_hidden_leave.take()"));
    assert!(enter.contains("hidden_cursor::crossed("));
    let leave = between(&client, "wl_pointer::Event::Leave {", "wl_pointer::Event::Motion {");
    assert!(leave.contains("state.last_hidden_leave ="));
}

/// `patches/gpui-pre-0.3.15-presentations.patch`: a scene counts once the
/// renderer gave it to the compositor, and one it could not present does not.
#[test]
fn a_scene_counts_once_it_was_presented() {
    let window = source("gpui/src/window.rs");
    assert!(window.contains("pub fn presentations(&self) -> usize"));
    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    let counted = "state.presentations += 1;";
    assert_eq!(wayland.matches(counted).count(), 1);
    let drawn = between(
        &wayland,
        "if renderer.draw_with_before_present(scene, ",
        "renderer.needs_redraw()",
    );
    let (presented, failed) = drawn.split_once("} else {").unwrap();
    assert!(presented.contains(counted));
    assert!(failed.contains("state.presentation.failed()"));
}

#[test]
fn wayland_targets_the_layer_at_the_output_named_by_its_display_id() {
    let display = source("gpui_linux/src/linux/wayland/display.rs");
    assert!(display.contains("DisplayId::new(self.id.protocol_id() as u64)"));
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let open = between(&client, "pub(crate) fn open_window(", "pub(crate) fn set_cursor_style(");
    assert!(open.contains("let target_output = params.display_id.and_then("));
    assert!(open.contains("id.protocol_id() as u64 == target_protocol_id"));
    assert!(between(open, "WaylandWindow::new(", ")?;").contains("target_output,"));
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    assert!(between(&window, "layer_shell.get_layer_surface(", ");").contains("target_output.as_ref()"));
}

#[test]
fn exact_layer_pixels_survive_wayland_resizes_and_keep_the_logical_destination() {
    let wayland = source("gpui_linux/src/linux/wayland/window.rs");
    let layer = between(&wayland, "fn set_layer_pixel_size(", "fn resize(");
    for requirement in [
        "WaylandSurfaceState::LayerShell",
        "state.viewport.is_none()",
        "state.globals.fractional_scale_manager.is_none()",
        "wl_surface::EVT_PREFERRED_BUFFER_SCALE_SINCE",
        "renderer.max_texture_size()",
        "state.layer_pixels = size",
        "renderer.update_drawable_size(pixels)",
    ] {
        assert!(layer.contains(requirement), "{requirement}");
    }
    let resize = between(&wayland, "pub fn set_size_and_scale(", "fn notify_resize(");
    assert!(resize.contains("state.layer_pixels.unwrap_or_else("));
    assert!(resize.contains("renderer.update_drawable_size(pixels)"));
    assert!(resize.contains("(state.bounds.size, state.scale)"));
    assert!(resize.contains("viewport.set_destination(f32::from(size.width)"));
    let content = between(&wayland, "fn content_size(", "fn set_layer_pixel_size(");
    assert!(content.contains("pixels.to_pixels(state.scale)"));
}

#[test]
fn wayland_displays_keep_the_oriented_current_mode_in_device_pixels() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let geometry = between(&client, "wl_output::Event::Geometry", "wl_output::Event::Mode");
    assert_eq!(geometry.matches("Transform::").count(), 4);
    for transform in ["_90", "_270", "Flipped90", "Flipped270"] {
        assert!(geometry.contains(&format!("Transform::{transform}")), "{transform}");
    }
    let complete = between(&client, "fn complete(&self) -> Option<Output>", "\n    }\n");
    assert!(complete.contains("if self.swap_axes"));
    assert!(complete.contains("size(mode.height, mode.width)"));
    let mode = between(&client, "wl_output::Event::Mode", "wl_output::Event::Done");
    assert!(mode.contains("flags.contains(wl_output::Mode::Current)"));
    assert!(mode.contains("size(DevicePixels(width), DevicePixels(height))"));
    let displays = between(&client, "pub(crate) fn displays(", "pub(crate) fn primary_display(");
    assert!(displays.contains("physical_size: output.bounds.size,"));
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    assert!(window.contains("physical_size: display.bounds.size,"));
    let display = source("gpui_linux/src/linux/wayland/display.rs");
    assert!(display.contains("Some(self.physical_size)"));
}

#[test]
fn a_wayland_dialog_holds_its_imported_parent_until_close() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(window.contains("importer.import_toplevel("));
    assert!(window.contains("imported.set_parent_of("));
    assert!(window.contains("imported.destroy();"));
    assert!(client.contains("zxdg_imported_v2::Event::Destroyed"));
}

#[test]
fn app_trees_share_the_wayland_connection_and_only_leave_with_a_rendered_frame() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(client.contains("app_trees: globals.bind(&qh, 1..=2, ()).ok().map("));
    let act = between(&client, "super::app_tree::wire::Event::Act {", "\n            }");
    assert!(act.contains("w.handle_tree_action(stamp, command, node, action)"));
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    let draw = between(&window, "fn draw(&self, scene: &Scene) {", "fn schedule_frame(");
    assert!(draw.contains("renderer.draw_with_before_present(scene, ||"));
    assert!(draw.contains("adapter.before_present(&state.surface"));
    let renderer = source("gpui_wgpu/src/wgpu_renderer.rs");
    let rendered = between(
        &renderer,
        "core.render_frame(scene, &frame_view, size, wgpu::Color::TRANSPARENT)",
        "core.resources.queue.present(frame)",
    );
    assert!(rendered.trim_end().ends_with("before_present();"));
    assert!(rendered.contains("return false;"));
}

/// `patches/gpui-pre-0.3.15-protocol-error.patch`: the event loop dispatches through the function
/// `protocol_error.rs` tests. GPUI's own dispatch leaves the program running with no connection.
#[test]
fn the_wayland_event_loop_ends_with_a_protocol_error() {
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    assert!(client.contains("super::dispatch::dispatch_pending(&conn, queue, &mut client)"));
    assert!(!client.contains("queue.dispatch_pending("));
}

#[test]
fn the_focused_wayland_window_can_discard_pending_key_composition() {
    let window = source("gpui_linux/src/linux/wayland/window.rs");
    let reset = between(&window, "fn reset_key_composition(", "\n    }");
    assert!(reset.contains("reset_key_composition(&self.0);"));
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let reset = between(&client, "fn reset_key_composition(", "fn sync_cursor_visibility(");
    assert!(reset.contains("self.keyboard_focused_window.as_ref().is_some_and(|w| w.ptr_eq(window))"));
    assert!(reset.contains("self.clear_key_composition();"));
    assert!(reset.contains("super::composition::reset(self.compose_state.as_mut(), &mut self.pre_edit_text)"));
}

#[test]
fn wayland_reports_only_modifier_presses_even_when_the_effective_state_does_not_change() {
    use xkbcommon::xkb::{Keysym, keysyms};

    for key in [keysyms::KEY_Shift_L, keysyms::KEY_Caps_Lock, keysyms::KEY_Num_Lock] {
        assert!(Keysym::new(key).is_modifier_key());
    }
    let client = source("gpui_linux/src/linux/wayland/client.rs");
    let press = between(
        &client,
        "wl_keyboard::KeyState::Pressed if keysym.is_modifier_key() => {",
        "wl_keyboard::KeyState::Pressed => {",
    );
    assert!(press.contains("focused_window.handle_modifier_press();"));
    assert_eq!(client.matches("handle_modifier_press()").count(), 1);
}
