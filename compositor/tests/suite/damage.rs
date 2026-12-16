//! Damage: the GLES renderer draws only what changed, and what it draws is
//! the frame it would have drawn whole.
//!
//! Each test keeps one target from frame to frame, as a display's buffer
//! does, and holds each frame beside the same scene drawn whole. Where EGL
//! cannot be loaded at all, a test is skipped, unless `FULCRUM_REQUIRE_EGL`
//! says it must load.

use crate::common;

use common::Compositor;
use crowbar_compositor::{
    State,
    geometry::Rect,
    image::Image,
    render::{OffscreenOutput, Renderer, render_output_offscreen},
};

thread_local! {
    /// The renderer and the kept target, on the compositor's thread.
    static KEPT: std::cell::RefCell<Option<(Renderer, OffscreenOutput)>> = const { std::cell::RefCell::new(None) };
}

/// The next frame drawn where it changed, its damage, and the same frame
/// drawn whole. None where there is no EGL.
fn next_frame(compositor: &Compositor) -> Option<(Image, Vec<Rect>, Image)> {
    compositor.with(|state: &mut State| {
        KEPT.with(|kept| {
            let mut kept = kept.borrow_mut();
            if kept.is_none() {
                *kept = Some((
                    Renderer::new(fulcrum_sys::skip::surfaceless_gles()?),
                    OffscreenOutput::default(),
                ));
            }
            let (renderer, output) = kept.as_mut()?;
            let number = state.outputs()[0].number;
            let (drawn, damage) = output.draw(state, number, renderer).unwrap();
            let mut fresh = Renderer::new(renderer.gles().clone());
            let whole = render_output_offscreen(state, number, &mut fresh).unwrap();
            Some((drawn, damage, whole))
        })
    })
}

fn same(drawn: &Image, whole: &Image) -> bool {
    drawn.pixels == whole.pixels
}

#[test]
fn a_commit_damages_its_window_alone_and_the_frame_is_whole() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let first = client
        .open_toplevel("one", "test.one", (200, 100), 0xff80_0000)
        .unwrap();
    let _second = client.open_toplevel("two", "test.two", (120, 80), 0xff00_0080).unwrap();
    client.roundtrip().unwrap();
    let Some((drawn, damage, whole)) = next_frame(&compositor) else {
        return;
    };
    assert_eq!(damage, [Rect::new(0, 0, 1280, 800)], "the first frame is drawn whole");
    assert!(same(&drawn, &whole));

    client.redraw(&first, (200, 100), 0xff00_8000).unwrap();
    client.roundtrip().unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();

    let window = compositor.with(|state| state.window_rects()[0]);
    assert_eq!(damage, [window], "only the window that committed is drawn");
    assert!(same(&drawn, &whole), "the frame drawn where it changed differs");
    assert_eq!(drawn.pixel(window.x + 10, window.y + 10), Some(0xff00_8000));
}

#[test]
fn a_window_that_goes_damages_where_it_was() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let _below = client
        .open_toplevel("below", "test.below", (300, 200), 0xff80_0000)
        .unwrap();
    let above = client
        .open_toplevel("above", "test.above", (120, 80), 0xff00_0080)
        .unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }
    let gone = compositor.with(|state| state.window_rects()[1]);

    client
        .request(
            above.toplevel,
            fulcrum_wire::protocol::xdg_shell::xdg_toplevel::Request::Destroy,
        )
        .unwrap();
    client.roundtrip().unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();

    assert!(
        damage.iter().any(|rect| rect.intersection(&gone) == gone),
        "{damage:?} leaves out {gone:?}"
    );
    assert!(same(&drawn, &whole), "the frame drawn where it changed differs");
}

#[test]
fn a_still_output_has_no_damage() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let _window = client
        .open_toplevel("still", "test.still", (200, 100), 0xff80_0000)
        .unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }

    let (drawn, damage, whole) = next_frame(&compositor).unwrap();

    assert!(damage.is_empty(), "{damage:?}");
    assert!(same(&drawn, &whole));
}

fn mark_opaque(client: &mut crowbar_probe::Client, surface: u32, size: (i32, i32)) -> u32 {
    use fulcrum_wire::{
        ObjectId,
        protocol::wayland::{wl_compositor, wl_region, wl_surface},
    };

    let global = client.compositor().unwrap();
    let region = client.new_id(wl_region::NAME);
    client
        .request(global, wl_compositor::Request::CreateRegion { id: region })
        .unwrap();
    client
        .request(
            region.0,
            wl_region::Request::Add {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            },
        )
        .unwrap();
    client
        .request(
            surface,
            wl_surface::Request::SetOpaqueRegion {
                region: Some(ObjectId(region.0)),
            },
        )
        .unwrap();
    region.0
}

#[test]
fn an_enlarged_opaque_crop_blends_its_edges_the_same_on_a_partial_redraw() {
    use super::viewporter::{set_destination, set_source, viewport};
    use fulcrum_wire::protocol::wayland::wl_region;

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let size = (160, 120);
    let green = 0xff00_8000;
    let window = client.open_toplevel("below", "test.below", size, 0xff00_0080).unwrap();
    let cover = client.open_subsurface(&window, size, green).unwrap();
    let view = viewport(&mut client, cover);
    set_source(&mut client, view, (1.0, 1.0, 80.0, 60.0));
    set_destination(&mut client, view, size);
    let region = mark_opaque(&mut client, cover, size);
    client.request(region, wl_region::Request::Destroy).unwrap();
    let crop = Rect::new(1, 1, 80, 60);
    let pixels = client
        .painted_buffer((82, 62), |x, y| if crop.contains(x, y) { green } else { 0 })
        .unwrap();
    client.show(cover, Some(&pixels)).unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }

    let at = compositor.with(|state| state.window_rects()[0]);
    client.redraw(&window, size, 0xff80_0000).unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage, [at]);
    assert_eq!(drawn.pixel(at.x + 30, at.y + 30), Some(green));
    assert_eq!(drawn.pixel(at.x, at.y + 30), whole.pixel(at.x, at.y + 30));
    assert!(same(&drawn, &whole));
}

#[test]
fn removing_a_crop_refreshes_pixels_outside_the_old_source() {
    check_transparent_padding(true);
}

#[test]
fn changing_to_xrgb_refreshes_alpha_outside_the_damaged_patch() {
    check_transparent_padding(false);
}

fn check_transparent_padding(cropped: bool) {
    use super::viewporter::{set_destination, set_source, viewport};
    use fulcrum_wire::{
        ObjectId,
        protocol::{
            viewporter::wp_viewport,
            wayland::{wl_buffer, wl_region, wl_shm, wl_shm_pool, wl_surface},
        },
    };

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let size = (160, 120);
    let green = 0xff00_8000;
    let red = 0xff80_0000;
    let window = client.open_toplevel("below", "test.below", size, green).unwrap();
    let cover = client.open_subsurface(&window, size, 0).unwrap();
    let view = cropped.then(|| {
        let view = viewport(&mut client, cover);
        set_source(&mut client, view, (40.0, 30.0, 80.0, 60.0));
        set_destination(&mut client, view, size);
        let region = mark_opaque(&mut client, cover, size);
        client.request(region, wl_region::Request::Destroy).unwrap();
        view
    });
    let middle = Rect::new(40, 30, 80, 60);
    let padded = client
        .painted_buffer(size, |x, y| if middle.contains(x, y) { green } else { 0 })
        .unwrap();
    client.show(cover, Some(&padded)).unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }

    let patch = Rect::new(70, 50, 5, 5);
    let replacement = client
        .painted_buffer(size, |x, y| if patch.contains(x, y) { red } else { green })
        .unwrap();
    let buffer = if let Some(view) = view {
        client.request(view, wp_viewport::Request::Destroy).unwrap();
        replacement.buffer
    } else {
        let id = client.new_id(wl_buffer::NAME);
        client
            .request(
                replacement.pool,
                wl_shm_pool::Request::CreateBuffer {
                    id,
                    offset: 0,
                    width: size.0,
                    height: size.1,
                    stride: size.0 * 4,
                    format: wl_shm::format::XRGB8888,
                },
            )
            .unwrap();
        id.0
    };
    client
        .request(
            cover,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            cover,
            wl_surface::Request::Damage {
                x: patch.x,
                y: patch.y,
                width: patch.width,
                height: patch.height,
            },
        )
        .unwrap();
    client.request(cover, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    let at = compositor.with(|state| state.window_rects()[0]);
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage, [at]);
    assert_eq!(drawn.pixel(at.x + patch.x, at.y + patch.y), Some(red));
    assert!(same(&drawn, &whole));

    client.redraw(&window, size, 0xff00_0080).unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage, [at]);
    assert_eq!(drawn.pixel(at.x + 10, at.y + 10), Some(green));
    assert!(same(&drawn, &whole));
}

#[test]
fn a_hole_in_an_opaque_subsurface_reveals_the_latest_frame_below() {
    use fulcrum_wire::{
        ObjectId,
        protocol::wayland::{wl_region, wl_surface},
    };

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let size = (160, 120);
    let green = 0xff00_8000;
    let red = 0xff80_0000;
    let window = client.open_toplevel("below", "test.below", size, 0xff00_0080).unwrap();
    let cover = client.open_subsurface(&window, size, green).unwrap();
    let region = mark_opaque(&mut client, cover, size);
    client.request(cover, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }

    let at = compositor.with(|state| state.window_rects()[0]);
    client.redraw(&window, size, red).unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage, [at]);
    assert!(same(&drawn, &whole));
    assert_eq!(drawn.pixel(at.x + 30, at.y + 30), Some(green));

    let hole = Rect::new(20, 20, 40, 40);
    client
        .request(
            region,
            wl_region::Request::Subtract {
                x: hole.x,
                y: hole.y,
                width: hole.width,
                height: hole.height,
            },
        )
        .unwrap();
    client
        .request(
            cover,
            wl_surface::Request::SetOpaqueRegion {
                region: Some(ObjectId(region)),
            },
        )
        .unwrap();
    client.request(region, wl_region::Request::Destroy).unwrap();
    let pixels = client
        .painted_buffer(size, |x, y| if hole.contains(x, y) { 0 } else { green })
        .unwrap();
    client.show(cover, Some(&pixels)).unwrap();
    client.roundtrip().unwrap();
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage, [at]);
    assert!(same(&drawn, &whole));
    assert_eq!(drawn.pixel(at.x + 30, at.y + 30), Some(red));
    assert_eq!(drawn.pixel(at.x + 10, at.y + 10), Some(green));
}

#[test]
fn a_focus_change_redraws_both_frames() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let _first = client
        .open_toplevel("one", "test.one", (200, 100), 0xff80_0000)
        .unwrap();
    let _second = client
        .open_toplevel("two", "test.two", (200, 100), 0xff00_0080)
        .unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }
    let first = compositor.with(|state| state.window_rects()[0]);
    compositor.pointer(first.x + 5, first.y + 5);
    compositor.with(|state| state.pointer_button(0x110, true, 0));
    compositor.with(|state| state.pointer_button(0x110, false, 0));
    client.roundtrip().unwrap();

    let (drawn, damage, whole) = next_frame(&compositor).unwrap();

    assert!(!damage.is_empty());
    assert!(same(&drawn, &whole), "the frame drawn where it changed differs");
}

#[test]
fn a_commit_that_damages_a_patch_redraws_that_patch_alone() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("one", "test.one", (200, 100), 0xff80_0000)
        .unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }
    let patch = Rect::new(20, 10, 30, 20);
    let buffer = client
        .painted_buffer(
            (200, 100),
            |x, y| {
                if patch.contains(x, y) { 0xff00_8000 } else { 0xff80_0000 }
            },
        )
        .unwrap();
    commit_patch(&mut client, window.surface, &buffer, patch);

    let (drawn, damage, whole) = next_frame(&compositor).unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    let expected = patch.translated(at.x, at.y);
    assert_eq!(damage, [expected], "more than the patch was drawn");
    assert!(same(&drawn, &whole), "the frame drawn where it changed differs");
    assert_eq!(drawn.pixel(at.x + 25, at.y + 15), Some(0xff00_8000));
}

fn commit_patch(client: &mut crowbar_probe::Client, surface: u32, buffer: &crowbar_probe::ShmBuffer, patch: Rect) {
    use fulcrum_wire::{ObjectId, protocol::wayland::wl_surface};

    client
        .request(
            surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            surface,
            wl_surface::Request::DamageBuffer {
                x: patch.x,
                y: patch.y,
                width: patch.width,
                height: patch.height,
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
}

#[test]
fn a_stable_viewport_copies_and_draws_only_the_changed_buffer_pixels() {
    use super::viewporter::{set_destination, viewport};

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let (red, green, blue) = (0xff80_0000, 0xff00_8000, 0xff00_0080);
    let window = client.open_toplevel("scaled", "test.scaled", (160, 100), red).unwrap();
    let view = viewport(&mut client, window.surface);
    for (size, destination) in [
        ((200, 125), (160, 100)),
        ((80, 50), (241, 151)),
        ((160, 100), (160, 100)),
    ] {
        set_destination(&mut client, view, destination);
        let start = client.shm_buffer(size, red).unwrap();
        client.show(window.surface, Some(&start)).unwrap();
        client.roundtrip().unwrap();
        if next_frame(&compositor).is_none() {
            return;
        }
        let at = compositor.with(|state| state.window_rects()[0]);
        let first = client.shm_buffer(size, green).unwrap();
        set_destination(&mut client, view, destination);
        commit_patch(&mut client, window.surface, &first, Rect::new(10, 10, 10, 10));
        let second = client.shm_buffer(size, blue).unwrap();
        commit_patch(
            &mut client,
            window.surface,
            &second,
            Rect::new(size.0 - 8, size.1 - 8, i32::MAX, i32::MAX),
        );
        let (drawn, damage, whole) = next_frame(&compositor).unwrap();
        assert_eq!(damage.len(), 2, "{size:?} to {destination:?} drew {damage:?}");
        assert!(
            damage
                .iter()
                .all(|r| r.width < at.width / 2 && r.height < at.height / 2)
        );
        assert_eq!(
            drawn.pixel(at.x + 15 * at.width / size.0, at.y + 15 * at.height / size.1),
            Some(green)
        );
        assert_eq!(drawn.pixel(at.x + at.width - 1, at.y + at.height - 1), Some(blue));
        assert_eq!(drawn.pixel(at.x + at.width / 2, at.y + at.height / 2), Some(red));
        assert!(
            same(&drawn, &whole),
            "{size:?} to {destination:?} missed filtered pixels"
        );
    }
}

#[test]
fn one_buffer_pixel_reaches_every_filtered_pixel_on_a_fractional_output() {
    use super::viewporter::{set_destination, viewport};

    let compositor = Compositor::start();
    compositor.with(|state| state.set_output_scale(state.outputs()[0].number, 150).unwrap());
    let mut client = compositor.app();
    let size = (80, 50);
    let red = 0xffff_0000;
    let window = client.open_toplevel("scaled", "test.scaled", size, red).unwrap();
    let view = viewport(&mut client, window.surface);
    set_destination(&mut client, view, (161, 101));
    client
        .request(
            window.surface,
            fulcrum_wire::protocol::wayland::wl_surface::Request::Commit,
        )
        .unwrap();
    client.roundtrip().unwrap();
    let Some((before, _, _)) = next_frame(&compositor) else {
        return;
    };

    let patch = Rect::new(76, 48, 1, 1);
    let buffer = client
        .painted_buffer(size, |x, y| if patch.contains(x, y) { 0xff00_ff00 } else { red })
        .unwrap();
    commit_patch(&mut client, window.surface, &buffer, patch);
    let (drawn, damage, whole) = next_frame(&compositor).unwrap();
    assert_eq!(damage.len(), 1);
    assert!(damage[0].width < 16 && damage[0].height < 16, "{damage:?}");
    assert!(before.pixels.iter().zip(&whole.pixels).filter(|(a, b)| a != b).count() > 1);
    assert!(same(&drawn, &whole));
}

#[test]
fn a_viewport_refreshes_the_whole_window_on_buffer_resize_or_mixed_damage() {
    use super::viewporter::{set_destination, viewport};
    use fulcrum_wire::protocol::wayland::wl_surface;

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("scaled", "test.scaled", (160, 100), 0xff80_0000)
        .unwrap();
    let view = viewport(&mut client, window.surface);
    set_destination(&mut client, view, (160, 100));
    client.request(window.surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    if next_frame(&compositor).is_none() {
        return;
    }
    let at = compositor.with(|state| state.window_rects()[0]);
    for (mixed, colour) in [(false, 0xff00_8000), (true, 0xff00_0080)] {
        let buffer = client.shm_buffer((200, 125), colour).unwrap();
        if mixed {
            client
                .request(
                    window.surface,
                    wl_surface::Request::Damage {
                        x: 100,
                        y: 60,
                        width: 20,
                        height: 10,
                    },
                )
                .unwrap();
        }
        commit_patch(&mut client, window.surface, &buffer, Rect::new(2, 2, 5, 5));
        let (drawn, damage, whole) = next_frame(&compositor).unwrap();
        assert_eq!(damage, [at]);
        assert_eq!(drawn.pixel(at.x + 110, at.y + 65), Some(colour));
        assert!(same(&drawn, &whole));
    }
}

#[test]
fn a_damaged_shm_commit_copies_only_the_damaged_square() {
    use fulcrum_wire::{ObjectId, protocol::wayland::wl_surface};

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let red = 0xff80_0000;
    let green = 0xff00_8000;
    let window = client.open_toplevel("one", "test.one", (200, 100), red).unwrap();
    client.roundtrip().unwrap();

    let second = client.shm_buffer((200, 100), green).unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(second.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 20,
                y: 10,
                width: 10,
                height: 10,
            },
        )
        .unwrap();
    client.request(window.surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(at.x + 20, at.y + 10), Some(green));
    assert_eq!(screen.pixel(at.x + 29, at.y + 19), Some(green));
    assert_eq!(screen.pixel(at.x + 19, at.y + 15), Some(red));
    assert_eq!(screen.pixel(at.x + 30, at.y + 15), Some(red));
    assert_eq!(screen.pixel(at.x + 25, at.y + 9), Some(red));
    assert_eq!(screen.pixel(at.x + 25, at.y + 20), Some(red));
}

#[test]
fn overlapping_damage_rectangles_copy_their_exact_union_and_stay_within_budget() {
    use fulcrum_wire::{ObjectId, protocol::wayland::wl_surface};

    let compositor = Compositor::start();
    compositor.with(|state| state.set_pixel_budget(200 * 100 * 4));
    let mut client = compositor.app();
    let red = 0xff80_0000;
    let green = 0xff00_8000;
    let blue = 0xff00_0080;
    let window = client.open_toplevel("one", "test.one", (200, 100), red).unwrap();
    client.roundtrip().unwrap();

    let buffer_green = client.shm_buffer((200, 100), green).unwrap();
    let buffer_blue = client.shm_buffer((200, 100), blue).unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer_green.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 10,
                y: 10,
                width: 20,
                height: 20,
            },
        )
        .unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 20,
                y: 20,
                width: 20,
                height: 20,
            },
        )
        .unwrap();
    client.request(window.surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(at.x + 12, at.y + 12), Some(green));
    assert_eq!(screen.pixel(at.x + 25, at.y + 25), Some(green));
    assert_eq!(screen.pixel(at.x + 35, at.y + 35), Some(green));
    assert_eq!(screen.pixel(at.x + 35, at.y + 12), Some(red));
    assert_eq!(screen.pixel(at.x + 12, at.y + 35), Some(red));

    for i in 0..8 {
        let buf = if i % 2 == 0 { &buffer_blue } else { &buffer_green };
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(buf.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
    }
    client.roundtrip().unwrap();
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(at.x + 4, at.y + 4), Some(green));
    assert_eq!(screen.pixel(at.x + 150, at.y + 50), Some(red));
}

#[test]
fn damage_with_new_size_scale_transform_or_viewport_copies_the_whole_buffer() {
    use fulcrum_wire::{
        Fixed, ObjectId,
        protocol::{
            viewporter::{wp_viewport, wp_viewporter},
            wayland::wl_surface,
        },
    };

    let red = 0xff80_0000;
    let green = 0xff00_8000;

    {
        let compositor = Compositor::start();
        let mut client = compositor.app();
        let window = client.open_toplevel("size", "test.size", (100, 100), red).unwrap();
        client.roundtrip().unwrap();
        let bigger = client.shm_buffer((120, 100), green).unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(bigger.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let at = compositor.with(|state| state.window_rects()[0]);
        let screen = compositor.screen(0);
        assert_eq!(screen.pixel(at.x + 90, at.y + 90), Some(green));
    }

    {
        let compositor = Compositor::start();
        let mut client = compositor.app();
        let window = client.open_toplevel("scale", "test.scale", (100, 100), red).unwrap();
        client.roundtrip().unwrap();
        let next = client.shm_buffer((100, 100), green).unwrap();
        client
            .request(window.surface, wl_surface::Request::SetBufferScale { scale: 2 })
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let at = compositor.with(|state| state.window_rects()[0]);
        let screen = compositor.screen(0);
        assert_eq!(screen.pixel(at.x + 40, at.y + 40), Some(green));
    }

    {
        let compositor = Compositor::start();
        let mut client = compositor.app();
        let window = client
            .open_toplevel("transform", "test.transform", (100, 100), red)
            .unwrap();
        client.roundtrip().unwrap();
        let next = client.shm_buffer((100, 100), green).unwrap();
        client
            .request(window.surface, wl_surface::Request::SetBufferTransform { transform: 1 })
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let at = compositor.with(|state| state.window_rects()[0]);
        let screen = compositor.screen(0);
        assert_eq!(screen.pixel(at.x + 90, at.y + 90), Some(green));
    }

    {
        let compositor = Compositor::start();
        let mut client = compositor.app();
        let window = client
            .open_toplevel("viewport", "test.viewport", (100, 100), red)
            .unwrap();
        client.roundtrip().unwrap();
        let viewporter = client.bind(wp_viewporter::NAME, 1).unwrap();
        let viewport = client.new_id(wp_viewport::NAME);
        client
            .request(
                viewporter,
                wp_viewporter::Request::GetViewport {
                    id: viewport,
                    surface: ObjectId(window.surface),
                },
            )
            .unwrap();
        client
            .request(
                viewport.0,
                wp_viewport::Request::SetSource {
                    x: Fixed::from_f64(0.0),
                    y: Fixed::from_f64(0.0),
                    width: Fixed::from_f64(100.0),
                    height: Fixed::from_f64(100.0),
                },
            )
            .unwrap();
        let next = client.shm_buffer((100, 100), green).unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let at = compositor.with(|state| state.window_rects()[0]);
        let screen = compositor.screen(0);
        assert_eq!(screen.pixel(at.x + 90, at.y + 90), Some(green));

        let blue = 0xff00_0080;
        let third = client.shm_buffer((100, 100), blue).unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(third.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let screen = compositor.screen(0);
        assert_eq!(screen.pixel(at.x + 90, at.y + 90), Some(blue));
    }
}

#[test]
fn damage_over_half_the_buffer_copies_the_whole_buffer() {
    use fulcrum_wire::{ObjectId, protocol::wayland::wl_surface};

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let red = 0xff80_0000;
    let green = 0xff00_8000;
    let window = client.open_toplevel("half", "test.half", (100, 100), red).unwrap();
    client.roundtrip().unwrap();

    let next = client.shm_buffer((100, 100), green).unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(next.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: 100,
                height: 51,
            },
        )
        .unwrap();
    client.request(window.surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(at.x + 50, at.y + 90), Some(green));
}

#[test]
fn surface_damage_at_scale_two_scales_into_buffer_pixels() {
    use fulcrum_wire::{ObjectId, protocol::wayland::wl_surface};

    let compositor = Compositor::start();
    let mut client = compositor.app();
    let red = 0xff80_0000;
    let green = 0xff00_8000;
    let surface = client.create_surface().unwrap();
    let first = client.shm_buffer((200, 100), red).unwrap();
    client
        .request(surface, wl_surface::Request::SetBufferScale { scale: 2 })
        .unwrap();
    client.show(surface, Some(&first)).unwrap();
    client.roundtrip().unwrap();

    let second = client.shm_buffer((200, 100), green).unwrap();
    client
        .request(
            surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(second.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            surface,
            wl_surface::Request::Damage {
                x: 10,
                y: 5,
                width: 5,
                height: 5,
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();

    let drawn = compositor.with(|state| state.render_root_surfaces());
    assert_eq!(drawn.len(), 1);
    assert_eq!((drawn[0].width, drawn[0].height), (100, 50));
    assert_eq!(drawn[0].pixel(10, 5), Some(green));
    assert_eq!(drawn[0].pixel(14, 9), Some(green));
    assert_eq!(drawn[0].pixel(9, 7), Some(red));
    assert_eq!(drawn[0].pixel(15, 7), Some(red));
}

#[test]
fn a_pool_truncated_under_a_damaged_rectangle_is_a_protocol_error() {
    use fulcrum_wire::{
        ObjectId,
        protocol::wayland::{wl_shm, wl_surface},
    };

    let compositor = Compositor::start();
    let red = 0xff80_0000;
    let green = 0xff00_8000;
    for truncated_len in [15 * 200 * 4, 80 * 200 * 4] {
        let mut client = compositor.app();
        let window = client.open_toplevel("trunc", "test.trunc", (200, 100), red).unwrap();
        client.roundtrip().unwrap();

        let truncated = client.shm_buffer((200, 100), green).unwrap();
        client.roundtrip().unwrap();
        rustix::fs::ftruncate(&truncated.file, truncated_len).unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(truncated.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                window.surface,
                wl_surface::Request::DamageBuffer {
                    x: 20,
                    y: 10,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(window.surface, wl_surface::Request::Commit).unwrap();
        let _ = client.roundtrip();
        let error = client.error.clone().expect("truncated damaged pool must error");
        assert_eq!(error.code, wl_shm::error::INVALID_FD);
        assert!(error.message.contains("SHM"), "{}", error.message);
    }

    let mut bystander = compositor.app();
    bystander.roundtrip().unwrap();
}

#[test]
fn synchronized_subsurface_held_commits_invalidate_whole_buffer_when_needed() {
    use fulcrum_wire::{
        ObjectId,
        protocol::wayland::{wl_subcompositor, wl_subsurface, wl_surface},
    };

    let red = 0xff80_0000;
    let green = 0xff00_8000;
    let blue = 0xff00_0080;

    let setup = |compositor: &Compositor| {
        let mut client = compositor.app();
        let parent = client.create_surface().unwrap();
        let child = client.create_surface().unwrap();
        let subcompositor = client.bind(wl_subcompositor::NAME, 1).unwrap();
        let sub = client.new_id(wl_subsurface::NAME);
        client
            .request(
                subcompositor,
                wl_subcompositor::Request::GetSubsurface {
                    id: sub,
                    surface: ObjectId(child),
                    parent: ObjectId(parent),
                },
            )
            .unwrap();
        let pbuf = client.shm_buffer((100, 100), red).unwrap();
        let cbuf = client.shm_buffer((100, 100), red).unwrap();
        client.show(child, Some(&cbuf)).unwrap();
        client.show(parent, Some(&pbuf)).unwrap();
        client.roundtrip().unwrap();
        (client, parent, child)
    };

    {
        let compositor = Compositor::start();
        let (mut client, parent, child) = setup(&compositor);
        let next = client.shm_buffer((100, 100), green).unwrap();
        client
            .request(
                child,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client
            .request(
                child,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client.request(parent, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let drawn = compositor.with(|state| state.render_root_surfaces());
        assert_eq!(drawn[0].pixel(80, 80), Some(green));
    }

    {
        let compositor = Compositor::start();
        let (mut client, parent, child) = setup(&compositor);
        let next = client.shm_buffer((100, 100), blue).unwrap();
        client
            .request(
                child,
                wl_surface::Request::Attach {
                    buffer: None,
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client
            .request(
                child,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                child,
                wl_surface::Request::DamageBuffer {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client.request(parent, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let drawn = compositor.with(|state| state.render_root_surfaces());
        assert_eq!(drawn[0].pixel(80, 80), Some(blue));
    }

    {
        let compositor = Compositor::start();
        let (mut client, parent, child) = setup(&compositor);
        let next = client.shm_buffer((100, 100), green).unwrap();
        client
            .request(child, wl_surface::Request::SetBufferScale { scale: 2 })
            .unwrap();
        client
            .request(
                child,
                wl_surface::Request::Damage {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client
            .request(child, wl_surface::Request::SetBufferScale { scale: 1 })
            .unwrap();
        client
            .request(
                child,
                wl_surface::Request::Attach {
                    buffer: Some(ObjectId(next.buffer)),
                    x: 0,
                    y: 0,
                },
            )
            .unwrap();
        client
            .request(
                child,
                wl_surface::Request::Damage {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
            )
            .unwrap();
        client.request(child, wl_surface::Request::Commit).unwrap();
        client.request(parent, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        let drawn = compositor.with(|state| state.render_root_surfaces());
        assert_eq!(drawn[0].pixel(80, 80), Some(green));
    }
}

#[test]
fn frame_materials_erase_old_shadows_and_do_no_work_when_unchanged() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut client = compositor.app();
    client
        .open_toplevel("work", "org.example.Work", (200, 120), 0xff00_8000)
        .unwrap();
    client.roundtrip().unwrap();
    let legacy = include_str!("../fixtures/shell-control/set_theme.request.json");
    assert_eq!(control.ask(legacy), r#"{"reply":"ok"}"#);
    let Some((base, _, _)) = next_frame(&compositor) else {
        return;
    };
    let styled = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    for request in [styled, legacy] {
        assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
        let (drawn, damage, whole) = next_frame(&compositor).unwrap();
        assert!(same(&drawn, &whole));
        assert_eq!(same(&drawn, &base), request == legacy);
        assert!(damage.iter().any(|r| r.contains(43, 80)));
        assert!(damage.iter().all(|r| !r.contains(400, 260)));
        assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
        let (still, damage, whole) = next_frame(&compositor).unwrap();
        assert!(same(&still, &whole));
        assert!(damage.is_empty(), "{damage:?}");
    }
}
