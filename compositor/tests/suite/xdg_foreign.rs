//! xdg-foreign: a window one client exports and another imports becomes the
//! parent of the importer's dialog. The dialog opens over it and stays above
//! it. A handle that names nothing does nothing, and ends no client.

use crate::common;

use common::Compositor;
use crowbar_compositor::geometry::Rect;
use crowbar_probe::{Client, KeyEvent, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        wayland::wl_surface,
        xdg_foreign_unstable_v2::{zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2},
        xdg_shell::{xdg_surface, xdg_toplevel},
    },
};

/// Exports a window and returns its exported object and handle.
pub(super) fn export(client: &mut Client, window: &Toplevel) -> (u32, String) {
    let exporter = client.bind(zxdg_exporter_v2::NAME, 1).unwrap();
    let exported = client.new_id(zxdg_exported_v2::NAME);
    client
        .request(
            exporter,
            zxdg_exporter_v2::Request::ExportToplevel {
                id: exported,
                surface: ObjectId(window.surface),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    let event = client
        .take_event(exported.0, "handle")
        .expect("an export is sent its handle");
    let [Arg::String(Some(handle))] = event.args.as_slice() else {
        panic!("a handle is one string: {event:?}");
    };
    (exported.0, handle.clone())
}

/// Imports a handle and returns the imported object.
pub(super) fn import(client: &mut Client, handle: &str) -> u32 {
    let importer = client.bind(zxdg_importer_v2::NAME, 1).unwrap();
    let imported = client.new_id(zxdg_imported_v2::NAME);
    client
        .request(
            importer,
            zxdg_importer_v2::Request::ImportToplevel {
                id: imported,
                handle: handle.into(),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    imported.0
}

/// Opens a window that names an imported window its parent before it maps.
pub(super) fn open_dialog(client: &mut Client, imported: u32, title: &str, size: (i32, i32)) -> Toplevel {
    client
        .open_toplevel_then(title, "test.dialog", size, 0xff00_8000, |client, window| {
            client.request(
                imported,
                zxdg_imported_v2::Request::SetParentOf {
                    surface: ObjectId(window.surface),
                },
            )
        })
        .unwrap()
}

/// Each window's title and rectangle, bottom to top.
fn stack(compositor: &Compositor) -> Vec<(String, Rect)> {
    compositor.with(|state| {
        state
            .window_requests()
            .into_iter()
            .map(|requests| requests.title)
            .zip(state.window_rects())
            .collect()
    })
}

fn titles(compositor: &Compositor) -> Vec<String> {
    stack(compositor).into_iter().map(|(title, _)| title).collect()
}

fn rect_of(compositor: &Compositor, title: &str) -> Rect {
    stack(compositor)
        .into_iter()
        .find(|(found, _)| found == title)
        .unwrap_or_else(|| panic!("no window {title}"))
        .1
}

fn has_parent(compositor: &Compositor, title: &'static str) -> bool {
    compositor.with(move |state| {
        state
            .window_requests()
            .into_iter()
            .find(|requests| requests.title == title)
            .is_some_and(|requests| requests.parent.is_some())
    })
}

fn centre(rect: Rect) -> (i32, i32) {
    (rect.x + rect.width / 2, rect.y + rect.height / 2)
}

fn served(client: &mut Client) -> bool {
    client.roundtrip().is_ok() && client.error.is_none()
}

#[test]
fn another_clients_dialog_opens_over_the_window_it_belongs_to_and_stays_above_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    assert_eq!(handle.len(), 32, "a handle is 128 random bits: {handle}");

    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    assert!(portal.take_event(imported, "destroyed").is_none());
    open_dialog(&mut portal, imported, "picker", (300, 200));

    assert!(has_parent(&compositor, "picker"));
    assert_eq!(titles(&compositor), ["editor", "picker"]);
    let (editor_rect, picker_rect) = (rect_of(&compositor, "editor"), rect_of(&compositor, "picker"));
    assert_eq!(
        centre(picker_rect),
        centre(editor_rect),
        "the dialog is not over its parent"
    );

    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (100, 50), 0xff00_0080)
        .unwrap();
    assert_eq!(titles(&compositor), ["editor", "picker", "other"]);
    let corner = (
        editor_rect.x + editor_rect.width - 10,
        editor_rect.y + editor_rect.height - 10,
    );
    compositor.click(corner.0, corner.1);
    assert_eq!(titles(&compositor), ["other", "editor", "picker"]);

    compositor.click(centre(picker_rect).0, centre(picker_rect).1);
    assert_eq!(titles(&compositor), ["other", "editor", "picker"]);
    for client in [&mut app, &mut portal, &mut other] {
        assert!(served(client));
    }
}

#[test]
fn a_dialog_over_a_window_near_the_edge_stays_inside_the_output() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let small = app
        .open_toplevel("small", "test.small", (100, 80), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &small);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (500, 400));

    let picker = rect_of(&compositor, "picker");
    let frame = crowbar_compositor::FRAME_WIDTH;
    assert!(
        picker.x >= frame && picker.y >= frame,
        "the dialog left the output: {picker:?}"
    );
    let (width, height) = common::OUTPUT_SIZE;
    assert!(picker.x + picker.width + frame <= width && picker.y + picker.height + frame <= height);
}

#[test]
fn a_dialog_whose_parent_is_set_in_its_own_client_opens_over_it_and_stays_above_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let main = app.open_toplevel("main", "test.main", (600, 400), 0xff80_0000).unwrap();
    app.open_toplevel_then("dialog", "test.main", (200, 100), 0xff00_8000, |client, window| {
        client.request(
            window.toplevel,
            xdg_toplevel::Request::SetParent {
                parent: Some(ObjectId(main.toplevel)),
            },
        )
    })
    .unwrap();
    assert_eq!(
        centre(rect_of(&compositor, "dialog")),
        centre(rect_of(&compositor, "main"))
    );

    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (100, 50), 0xff00_0080)
        .unwrap();
    let main_rect = rect_of(&compositor, "main");
    compositor.click(main_rect.x + main_rect.width - 10, main_rect.y + main_rect.height - 10);
    assert_eq!(titles(&compositor), ["other", "main", "dialog"]);
}

#[test]
fn a_parent_set_after_both_windows_map_lifts_the_dialog_above_it() {
    let compositor = Compositor::start();
    let mut portal = compositor.app();
    let picker = portal
        .open_toplevel("picker", "test.dialog", (300, 200), 0xff00_8000)
        .unwrap();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    assert_eq!(titles(&compositor), ["picker", "editor"]);

    let (_, handle) = export(&mut app, &editor);
    let imported = import(&mut portal, &handle);
    portal
        .request(
            imported,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(picker.surface),
            },
        )
        .unwrap();
    portal.roundtrip().unwrap();

    assert!(has_parent(&compositor, "picker"));
    assert_eq!(titles(&compositor), ["editor", "picker"]);
}

#[test]
fn an_unknown_handle_names_nothing_and_ends_no_client() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);

    let mut portal = compositor.app();
    let guessed: String = handle.chars().rev().collect();
    for unknown in ["", "not-a-handle", guessed.as_str()] {
        let imported = import(&mut portal, unknown);
        assert!(
            portal.take_event(imported, "destroyed").is_some(),
            "an import of {unknown:?} was not told it names nothing"
        );
    }
    let imported = import(&mut portal, "not-a-handle");
    open_dialog(&mut portal, imported, "picker", (300, 200));

    assert!(!has_parent(&compositor, "picker"));
    assert!(served(&mut portal));
    assert!(served(&mut app));
}

#[test]
fn a_handle_whose_export_is_destroyed_names_nothing_and_its_dialog_lets_go() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (exported, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    assert!(has_parent(&compositor, "picker"));

    app.request(exported, zxdg_exported_v2::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    portal.roundtrip().unwrap();

    assert!(portal.take_event(imported, "destroyed").is_some());
    assert!(!has_parent(&compositor, "picker"), "the parent outlived its export");
    let stale = import(&mut portal, &handle);
    assert!(portal.take_event(stale, "destroyed").is_some());
    let late = portal
        .open_toplevel("late", "test.dialog", (100, 50), 0xff00_8000)
        .unwrap();
    portal
        .request(
            imported,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(late.surface),
            },
        )
        .unwrap();
    assert!(served(&mut portal));
    assert!(!has_parent(&compositor, "late"));
    assert!(served(&mut app));
    assert_eq!(compositor.with(|state| state.foreign_counts()), (0, 2, 0));
}

#[test]
fn a_handle_whose_window_is_destroyed_names_nothing_and_its_dialog_lets_go() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    // Probe answers each configure on read, so drain events before destroying.
    app.roundtrip().unwrap();

    app.request(editor.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.request(editor.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    app.request(editor.surface, wl_surface::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    portal.roundtrip().unwrap();

    assert!(portal.take_event(imported, "destroyed").is_some());
    assert!(!has_parent(&compositor, "picker"));
    assert_eq!(titles(&compositor), ["picker"]);
    let stale = import(&mut portal, &handle);
    assert!(portal.take_event(stale, "destroyed").is_some());
    assert!(served(&mut portal));
    assert!(served(&mut app));
}

#[test]
fn a_client_that_goes_takes_its_exports_and_imports_with_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));

    drop(app);
    portal
        .wait_until(|portal| {
            portal
                .events
                .iter()
                .any(|event| event.object == imported && event.name == "destroyed")
        })
        .unwrap();
    assert!(!has_parent(&compositor, "picker"));
    assert!(served(&mut portal));

    drop(portal);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while compositor.client_count() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(compositor.with(|state| state.foreign_counts()), (0, 0, 0));
}

#[test]
fn two_clients_cannot_make_their_windows_each_others_parent() {
    let compositor = Compositor::start();
    let mut first = compositor.app();
    let one = first.open_toplevel("one", "test.one", (300, 200), 0xff80_0000).unwrap();
    let mut second = compositor.app();
    let two = second
        .open_toplevel("two", "test.two", (300, 200), 0xff00_8000)
        .unwrap();
    let (_, handle_one) = export(&mut first, &one);
    let (_, handle_two) = export(&mut second, &two);

    let imported_two = import(&mut first, &handle_two);
    first
        .request(
            imported_two,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(one.surface),
            },
        )
        .unwrap();
    let imported_one = import(&mut second, &handle_one);
    second
        .request(
            imported_one,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(two.surface),
            },
        )
        .unwrap();

    assert!(served(&mut first));
    assert!(served(&mut second));
    assert!(has_parent(&compositor, "one"));
    assert!(
        !has_parent(&compositor, "two"),
        "the two windows are each other's parent"
    );
}

#[test]
fn only_a_toplevel_may_be_exported_or_given_a_parent() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let bare = app.create_surface().unwrap();
    let exporter = app.bind(zxdg_exporter_v2::NAME, 1).unwrap();
    let exported = app.new_id(zxdg_exported_v2::NAME);
    app.request(
        exporter,
        zxdg_exporter_v2::Request::ExportToplevel {
            id: exported,
            surface: ObjectId(bare),
        },
    )
    .unwrap();
    assert!(app.roundtrip().is_err());
    assert_eq!(
        app.error.clone().unwrap().code,
        zxdg_exporter_v2::error::INVALID_SURFACE
    );

    let mut owner = compositor.app();
    let editor = owner
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut owner, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    let bare = portal.create_surface().unwrap();
    portal
        .request(
            imported,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(bare),
            },
        )
        .unwrap();
    assert!(portal.roundtrip().is_err());
    assert_eq!(
        portal.error.clone().unwrap().code,
        zxdg_imported_v2::error::INVALID_SURFACE
    );
    assert!(served(&mut owner), "the exporter paid for the importer's mistake");
}

#[test]
fn an_import_destroyed_takes_back_the_parent_it_gave() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    assert!(has_parent(&compositor, "picker"));

    portal.request(imported, zxdg_imported_v2::Request::Destroy).unwrap();
    assert!(served(&mut portal));
    assert!(!has_parent(&compositor, "picker"));
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 0, 0));
    assert!(served(&mut app));
}

#[test]
fn a_window_unmapped_stays_exported() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    app.show(editor.surface, None).unwrap();
    app.roundtrip().unwrap();
    assert!(titles(&compositor).is_empty());

    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    assert!(portal.take_event(imported, "destroyed").is_none());
    open_dialog(&mut portal, imported, "picker", (300, 200));
    assert!(
        !has_parent(&compositor, "picker"),
        "a window that is not mapped became a parent"
    );
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 1, 0));

    map_again(&mut app, &editor, (600, 400));
    assert!(!has_parent(&compositor, "picker"));
    assert!(served(&mut portal));
}

#[test]
fn a_client_may_import_its_own_window_but_not_make_it_its_own_parent() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let imported = import(&mut app, &handle);
    app.request(
        imported,
        zxdg_imported_v2::Request::SetParentOf {
            surface: ObjectId(editor.surface),
        },
    )
    .unwrap();
    assert!(served(&mut app));
    assert!(!has_parent(&compositor, "editor"));

    open_dialog(&mut app, imported, "dialog", (200, 100));
    assert!(has_parent(&compositor, "dialog"));
}

/// A client that makes and destroys dialogs under one import leaves the
/// compositor holding nothing for them.
#[test]
fn an_import_keeps_nothing_of_a_dialog_that_is_gone() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    for _ in 0..3 {
        let dialog = open_dialog(&mut portal, imported, "picker", (300, 200));
        portal.request(dialog.toplevel, xdg_toplevel::Request::Destroy).unwrap();
        portal
            .request(dialog.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
        portal.request(dialog.surface, wl_surface::Request::Destroy).unwrap();
        portal.roundtrip().unwrap();
    }
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 1, 0));
}

/// A loop that runs through another client's window is that client's doing
/// too: `xdg_toplevel.set_parent` leaves the parent unset and ends no one.
#[test]
fn a_loop_through_another_clients_window_ends_no_client() {
    let compositor = Compositor::start();
    let mut first = compositor.app();
    let x = first.open_toplevel("x", "test.first", (300, 200), 0xff80_0000).unwrap();
    let mut second = compositor.app();
    let w = second
        .open_toplevel("w", "test.second", (300, 200), 0xff00_8000)
        .unwrap();
    let v = second
        .open_toplevel("v", "test.second", (300, 200), 0xff00_0080)
        .unwrap();
    let (_, handle_w) = export(&mut second, &w);
    let imported_w = import(&mut first, &handle_w);
    first
        .request(
            imported_w,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(x.surface),
            },
        )
        .unwrap();
    let (_, handle_x) = export(&mut first, &x);
    let imported_x = import(&mut second, &handle_x);
    second
        .request(
            imported_x,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(v.surface),
            },
        )
        .unwrap();
    assert!(served(&mut first));

    second
        .request(
            w.toplevel,
            xdg_toplevel::Request::SetParent {
                parent: Some(ObjectId(v.toplevel)),
            },
        )
        .unwrap();
    assert!(served(&mut second), "{:?}", second.error);
    assert!(!has_parent(&compositor, "w"));
    assert!(served(&mut first));
}

/// A window's parent, as its requests name it.
fn parent_of(compositor: &Compositor, title: &'static str) -> Option<u64> {
    compositor.with(move |state| {
        state
            .window_requests()
            .into_iter()
            .find(|requests| requests.title == title)
            .unwrap_or_else(|| panic!("no window {title}"))
            .parent
    })
}

/// Maps a window again after a null buffer unmapped it: an empty commit,
/// the configure, then a buffer.
fn map_again(client: &mut Client, window: &Toplevel, size: (i32, i32)) {
    client.request(window.surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    client.redraw(window, size, 0xff80_0000).unwrap();
}

/// The person moved to another workspace while the portal started: its
/// picker opens on the workspace of the window it belongs to.
#[test]
fn a_dialog_opens_on_its_parents_workspace_whichever_is_showing() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);

    compositor.with(|state| state.show_workspace(2));
    open_dialog(&mut portal, imported, "picker", (300, 200));
    assert!(has_parent(&compositor, "picker"));
    assert!(
        compositor.with(|state| state.window_rects()).is_empty(),
        "the dialog opened on the workspace showing, away from its parent"
    );

    compositor.with(|state| state.show_workspace(1));
    assert_eq!(titles(&compositor), ["editor", "picker"]);
    assert_eq!(
        centre(rect_of(&compositor, "picker")),
        centre(rect_of(&compositor, "editor"))
    );
}

/// xdg-shell: when a parent unmaps, its children take its own parent, or
/// none, and mapping it again does not bring them back.
#[test]
fn a_window_that_unmaps_passes_its_dialogs_to_its_own_parent_and_does_not_take_them_back() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let grand = app
        .open_toplevel("grand", "test.main", (600, 400), 0xff80_0000)
        .unwrap();
    let set_parent = |parent: Toplevel| {
        move |client: &mut Client, window: &Toplevel| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(parent.toplevel)),
                },
            )
        }
    };
    let main = app
        .open_toplevel_then("main", "test.main", (400, 300), 0xff00_8000, set_parent(grand))
        .unwrap();
    app.open_toplevel_then("dialog", "test.main", (200, 100), 0xff00_0080, set_parent(main))
        .unwrap();
    let grand_id = parent_of(&compositor, "main");
    assert!(grand_id.is_some());
    assert_ne!(parent_of(&compositor, "dialog"), grand_id);

    app.show(main.surface, None).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(parent_of(&compositor, "dialog"), grand_id);

    map_again(&mut app, &main, (400, 300));
    assert_eq!(parent_of(&compositor, "dialog"), grand_id);
    assert_eq!(titles(&compositor), ["grand", "dialog", "main"]);
    assert!(served(&mut app));
}

/// The same for a parent another client exported: the import no longer
/// holds the dialog's parent once the window it names unmaps.
#[test]
fn an_exported_window_that_unmaps_lets_go_of_its_dialog_for_good() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    app.roundtrip().unwrap();

    app.show(editor.surface, None).unwrap();
    app.roundtrip().unwrap();
    assert!(!has_parent(&compositor, "picker"));
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 1, 0));

    map_again(&mut app, &editor, (600, 400));
    assert!(!has_parent(&compositor, "picker"));
    assert_eq!(titles(&compositor), ["picker", "editor"]);
    assert!(served(&mut portal));
}

/// A dialog given a parent by one import, let go, then given it by a
/// second: destroying the second takes the parent back, whatever the first
/// once gave.
#[test]
fn an_import_destroyed_takes_back_the_parent_it_gave_even_if_an_earlier_import_once_gave_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let first = import(&mut portal, &handle);
    let picker = open_dialog(&mut portal, first, "picker", (300, 200));
    portal
        .request(picker.toplevel, xdg_toplevel::Request::SetParent { parent: None })
        .unwrap();
    portal.roundtrip().unwrap();
    assert!(!has_parent(&compositor, "picker"));

    let second = import(&mut portal, &handle);
    portal
        .request(
            second,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(picker.surface),
            },
        )
        .unwrap();
    portal.roundtrip().unwrap();
    assert!(has_parent(&compositor, "picker"));

    portal.request(second, zxdg_imported_v2::Request::Destroy).unwrap();
    assert!(served(&mut portal));
    assert!(
        !has_parent(&compositor, "picker"),
        "a stale import still held the parent"
    );
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 1, 0));
}

/// Two imports of the same window that both gave a dialog its parent: it
/// keeps that parent until the last of them goes.
#[test]
fn a_parent_two_imports_gave_lasts_until_both_are_destroyed() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let first = import(&mut portal, &handle);
    let picker = open_dialog(&mut portal, first, "picker", (300, 200));
    let second = import(&mut portal, &handle);
    portal
        .request(
            second,
            zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(picker.surface),
            },
        )
        .unwrap();
    portal.request(first, zxdg_imported_v2::Request::Destroy).unwrap();
    assert!(served(&mut portal));
    assert!(has_parent(&compositor, "picker"));
    portal.request(second, zxdg_imported_v2::Request::Destroy).unwrap();
    assert!(served(&mut portal));
    assert!(!has_parent(&compositor, "picker"));
}

/// A client that imports its own window, parents a dialog through the
/// import, then sets the same parent with `xdg_toplevel.set_parent`: the
/// newer, direct parent outlives the import.
#[test]
fn a_parent_set_directly_after_an_import_gave_it_outlives_the_import() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let imported = import(&mut app, &handle);
    let dialog = open_dialog(&mut app, imported, "dialog", (200, 100));
    app.request(
        dialog.toplevel,
        xdg_toplevel::Request::SetParent {
            parent: Some(ObjectId(editor.toplevel)),
        },
    )
    .unwrap();
    app.request(imported, zxdg_imported_v2::Request::Destroy).unwrap();
    assert!(served(&mut app));
    assert!(
        has_parent(&compositor, "dialog"),
        "the import took a parent it no longer held"
    );
    assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 0, 0));
}

/// A loop made of one client's windows alone is that client's mistake,
/// even where another client's window sits above them in the chain.
#[test]
fn a_loop_of_ones_own_windows_under_another_clients_window_is_invalid_parent() {
    let compositor = Compositor::start();
    let mut owner = compositor.app();
    let other = owner
        .open_toplevel("other", "test.other", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut owner, &other);
    let mut app = compositor.app();
    let imported = import(&mut app, &handle);
    let s = open_dialog(&mut app, imported, "s", (300, 200));
    let p = app
        .open_toplevel_then("p", "test.dialog", (200, 100), 0xff00_0080, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(s.toplevel)),
                },
            )
        })
        .unwrap();
    assert!(served(&mut app));

    app.request(
        s.toplevel,
        xdg_toplevel::Request::SetParent {
            parent: Some(ObjectId(p.toplevel)),
        },
    )
    .unwrap();
    assert!(app.roundtrip().is_err(), "the loop was let pass");
    assert_eq!(app.error.clone().unwrap().code, xdg_toplevel::error::INVALID_PARENT);
    assert!(served(&mut owner));
}

fn set_parent(parent: Toplevel) -> impl FnOnce(&mut Client, &Toplevel) -> Result<(), crowbar_probe::Error> {
    move |client: &mut Client, window: &Toplevel| {
        client.request(
            window.toplevel,
            xdg_toplevel::Request::SetParent {
                parent: Some(ObjectId(parent.toplevel)),
            },
        )
    }
}

/// xdg-shell: a parent that is not mapped is no parent. The dialog opens
/// as a window of its own, takes the keyboard as a new window does, and
/// holds nothing of the parent once that parent is destroyed.
#[test]
fn a_parent_that_is_not_mapped_is_no_parent() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let hidden = app
        .open_toplevel("hidden", "test.main", (600, 400), 0xff80_0000)
        .unwrap();
    app.show(hidden.surface, None).unwrap();
    app.roundtrip().unwrap();
    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (100, 50), 0xff00_0080)
        .unwrap();
    app.take_keys().unwrap();

    app.open_toplevel_then("dialog", "test.main", (200, 100), 0xff00_8000, set_parent(hidden))
        .unwrap();
    assert!(!has_parent(&compositor, "dialog"));
    let keys = app.take_keys().unwrap();
    assert!(
        keys.iter().any(|event| matches!(event, KeyEvent::Enter { .. })),
        "the dialog did not take the keyboard: {keys:?}"
    );

    app.request(hidden.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.request(hidden.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    app.request(hidden.surface, wl_surface::Request::Destroy).unwrap();
    assert!(served(&mut app));
    assert!(!has_parent(&compositor, "dialog"));
}

/// A dialog of an imported dialog, passed up to the other client's window
/// when its own parent unmaps, lets go of that window when the import goes.
#[test]
fn a_parent_passed_up_from_an_imported_dialog_goes_with_the_import() {
    for destroy in [false, true] {
        let compositor = Compositor::start();
        let mut app = compositor.app();
        let editor = app
            .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
            .unwrap();
        let (_, handle) = export(&mut app, &editor);
        let mut portal = compositor.app();
        let imported = import(&mut portal, &handle);
        let picker = open_dialog(&mut portal, imported, "picker", (300, 200));
        portal
            .open_toplevel_then("confirm", "test.dialog", (150, 80), 0xff00_0080, set_parent(picker))
            .unwrap();

        if destroy {
            portal.request(picker.toplevel, xdg_toplevel::Request::Destroy).unwrap();
            portal
                .request(picker.xdg_surface, xdg_surface::Request::Destroy)
                .unwrap();
            portal.request(picker.surface, wl_surface::Request::Destroy).unwrap();
        } else {
            portal.show(picker.surface, None).unwrap();
        }
        portal.roundtrip().unwrap();
        assert!(has_parent(&compositor, "confirm"), "destroy: {destroy}");

        portal.request(imported, zxdg_imported_v2::Request::Destroy).unwrap();
        assert!(served(&mut portal));
        assert!(
            !has_parent(&compositor, "confirm"),
            "the other client's window stayed the parent with no import holding it (destroy: {destroy})"
        );
        assert_eq!(compositor.with(|state| state.foreign_counts()), (1, 0, 0));
    }
}

/// A picker moved to another workspace takes the window it belongs to
/// along, and moving that window takes the picker.
#[test]
fn a_dialog_and_its_parent_move_between_workspaces_together() {
    const KEY_SUPER: u32 = 125;
    const KEY_SHIFT: u32 = 42;
    const KEY_1: u32 = 2;
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (100, 50), 0xff00_0080)
        .unwrap();
    let picker = rect_of(&compositor, "picker");
    compositor.click(centre(picker).0, centre(picker).1);

    let shown = || compositor.with(|state| state.window_rects()).len();
    compositor.chord(&[KEY_SUPER, KEY_SHIFT, KEY_1 + 2]);
    assert_eq!(shown(), 1, "the picker left the window it belongs to behind");
    compositor.chord(&[KEY_SUPER, KEY_1 + 2]);
    assert_eq!(shown(), 2);

    let editor_rect = rect_of(&compositor, "editor");
    compositor.click(
        editor_rect.x + editor_rect.width - 10,
        editor_rect.y + editor_rect.height - 10,
    );
    compositor.chord(&[KEY_SUPER, KEY_SHIFT, KEY_1]);
    assert_eq!(shown(), 0, "the window left its picker behind");
    compositor.chord(&[KEY_SUPER, KEY_1]);
    assert_eq!(titles(&compositor), ["other", "editor", "picker"]);
    for client in [&mut app, &mut portal, &mut other] {
        assert!(served(client));
    }
}

/// Raising a dialog brings the window it belongs to up beneath it, so no
/// other window sits between them.
#[test]
fn raising_a_dialog_raises_its_parent_beneath_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let main = app.open_toplevel("main", "test.main", (600, 400), 0xff80_0000).unwrap();
    app.open_toplevel_then("dialog", "test.main", (200, 100), 0xff00_8000, set_parent(main))
        .unwrap();
    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (100, 50), 0xff00_0080)
        .unwrap();
    assert_eq!(titles(&compositor), ["main", "dialog", "other"]);

    let dialog = rect_of(&compositor, "dialog");
    compositor.click(centre(dialog).0, centre(dialog).1);
    assert_eq!(titles(&compositor), ["other", "main", "dialog"]);
    assert!(served(&mut app));
}

/// A picker whose parent is another client's dialog takes that dialog's own
/// parent when the dialog goes, and lets go of it when its import goes.
#[test]
fn a_parent_passed_up_across_an_import_goes_with_the_import() {
    for destroy in [false, true] {
        let compositor = Compositor::start();
        let mut app = compositor.app();
        let main = app.open_toplevel("main", "test.main", (600, 400), 0xff80_0000).unwrap();
        let settings = app
            .open_toplevel_then("settings", "test.main", (400, 300), 0xff00_8000, set_parent(main))
            .unwrap();
        let (_, handle) = export(&mut app, &settings);
        let mut portal = compositor.app();
        let imported = import(&mut portal, &handle);
        open_dialog(&mut portal, imported, "picker", (300, 200));

        if destroy {
            app.request(settings.toplevel, xdg_toplevel::Request::Destroy).unwrap();
        } else {
            app.show(settings.surface, None).unwrap();
        }
        app.roundtrip().unwrap();
        assert!(served(&mut portal));
        if !destroy {
            assert!(has_parent(&compositor, "picker"));
        }

        portal.request(imported, zxdg_imported_v2::Request::Destroy).unwrap();
        assert!(served(&mut portal));
        assert!(
            !has_parent(&compositor, "picker"),
            "the other client's window stayed the parent with no import holding it (destroy: {destroy})"
        );
    }
}

/// A dialog over a window of the shell's moves without it.
#[test]
fn moving_a_dialog_leaves_the_shells_window_where_it_is() {
    const KEY_SUPER: u32 = 125;
    const KEY_SHIFT: u32 = 42;
    const KEY_1: u32 = 2;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let panel = shell
        .open_toplevel("panel", "test.panel", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = export(&mut shell, &panel);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    open_dialog(&mut portal, imported, "picker", (300, 200));
    assert!(has_parent(&compositor, "picker"));
    let picker = rect_of(&compositor, "picker");
    compositor.click(centre(picker).0, centre(picker).1);

    compositor.chord(&[KEY_SUPER, KEY_SHIFT, KEY_1 + 2]);
    assert_eq!(compositor.with(|state| state.window_rects()).len(), 1);
    assert!(served(&mut shell));
}

/// Raising a dialog of a dialog brings each window it belongs to up in
/// turn, so a sibling dialog never sits between it and its parent.
#[test]
fn raising_a_dialog_of_a_dialog_keeps_its_siblings_out_from_between() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let main = app.open_toplevel("main", "test.main", (600, 400), 0xff80_0000).unwrap();
    let settings = app
        .open_toplevel_then("settings", "test.main", (400, 300), 0xff00_8000, set_parent(main))
        .unwrap();
    app.open_toplevel_then("confirm", "test.main", (100, 60), 0xff00_0080, set_parent(settings))
        .unwrap();
    app.open_toplevel_then("about", "test.main", (120, 28), 0xff80_8000, set_parent(main))
        .unwrap();
    assert_eq!(titles(&compositor), ["main", "settings", "confirm", "about"]);

    let confirm = rect_of(&compositor, "confirm");
    let edge = (centre(confirm).0, confirm.y + confirm.height - 2);
    assert!(!rect_of(&compositor, "about").contains(edge.0, edge.1));
    compositor.click(edge.0, edge.1);
    assert_eq!(titles(&compositor), ["main", "about", "settings", "confirm"]);
    assert!(served(&mut app));
}

/// A dialog whose parent is another client's window, itself a dialog
/// through a second import, is left with no parent when that window
/// unmaps: it never imported the window beyond it.
#[test]
fn a_parent_two_imports_away_is_no_parent() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let editor = app
        .open_toplevel("editor", "test.editor", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, editor_handle) = export(&mut app, &editor);
    let mut portal = compositor.app();
    let editor_import = import(&mut portal, &editor_handle);
    let picker = open_dialog(&mut portal, editor_import, "picker", (300, 200));
    let (_, picker_handle) = export(&mut portal, &picker);
    let mut third = compositor.app();
    let picker_import = import(&mut third, &picker_handle);
    open_dialog(&mut third, picker_import, "confirm", (150, 80));
    assert!(has_parent(&compositor, "confirm"));

    portal.show(picker.surface, None).unwrap();
    portal.roundtrip().unwrap();
    assert!(
        !has_parent(&compositor, "confirm"),
        "a window two imports away became the parent"
    );
    for client in [&mut app, &mut portal, &mut third] {
        assert!(served(client));
    }
}
