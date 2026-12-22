//! The GLES renderer draws what the CPU renderer draws.
//!
//! Each test draws an output both ways and compares them pixel by pixel, a
//! step of rounding apart. The GPU here is Mesa's surfaceless platform: the
//! machine's GPU where it has one, and Mesa's software renderer where it has
//! none, as on CI. Where EGL cannot be loaded at all, a test is skipped,
//! unless `FULCRUM_REQUIRE_EGL` says it must load.

use crate::common;

use common::Compositor;
use crowbar_compositor::{image::Image, render::Renderer};
use crowbar_probe::LayerRequest;
use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::anchor::{LEFT, RIGHT, TOP};

/// Both renderers' frames of the first output: the CPU's, then the GPU's.
fn both(compositor: &Compositor) -> Option<(Image, Image)> {
    compositor.with(|state| {
        let gles = fulcrum_sys::skip::surfaceless_gles()?;
        let mut renderer = Renderer::new(gles);
        let number = state.outputs()[0].number;
        let cpu = state.render_output(number).unwrap();
        let gpu = crowbar_compositor::render::render_output_offscreen(state, number, &mut renderer).unwrap();
        Some((cpu, gpu))
    })
}

/// Where the two frames differ by more than rounding.
pub(super) fn differences(cpu: &Image, gpu: &Image) -> Vec<(i32, i32, u32, u32)> {
    assert_eq!((cpu.width, cpu.height), (gpu.width, gpu.height));
    let close =
        |a: u32, b: u32| (0..4).all(|channel| ((a >> (channel * 8)) & 0xff).abs_diff((b >> (channel * 8)) & 0xff) <= 2);
    let mut found = Vec::new();
    for y in 0..cpu.height {
        for x in 0..cpu.width {
            let (a, b) = (cpu.pixel(x, y).unwrap(), gpu.pixel(x, y).unwrap());
            if !close(a, b) {
                found.push((x, y, a, b));
            }
        }
    }
    found
}

#[track_caller]
fn assert_same(compositor: &Compositor) {
    let Some((cpu, gpu)) = both(compositor) else { return };
    let found = differences(&cpu, &gpu);
    assert!(
        found.is_empty(),
        "{} pixels differ, the first at {:?} (CPU {:#010x}, GPU {:#010x})",
        found.len(),
        (found[0].0, found[0].1),
        found[0].2,
        found[0].3
    );
}

#[test]
fn windows_and_the_shells_bar_look_the_same_on_the_gpu() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-bar",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 44),
                exclusive_zone: 44,
                keyboard: 0,
            },
            0xff20_4060,
        )
        .unwrap();
    let mut client = compositor.app();
    client
        .open_toplevel("one", "test.one", (300, 200), 0xffc0_3030)
        .unwrap();
    client
        .open_toplevel("two", "test.two", (200, 300), 0xff30_c030)
        .unwrap();
    client.roundtrip().unwrap();

    assert_same(&compositor);
}

#[test]
fn a_translucent_subsurface_blends_the_same_on_the_gpu() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("window", "test.blend", (300, 200), 0xff00_00c0)
        .unwrap();
    // Half-transparent green, premultiplied.
    client.open_subsurface(&window, (100, 100), 0x8000_8000).unwrap();
    client.roundtrip().unwrap();

    assert_same(&compositor);
}

thread_local! {
    /// A renderer kept on the compositor's thread from one frame to the next.
    static KEPT: std::cell::RefCell<Option<Renderer>> = const { std::cell::RefCell::new(None) };
}

/// The GPU's frame of the first output, drawn by the renderer kept on the
/// compositor's thread, and the CPU's beside it.
pub(super) fn both_kept(compositor: &Compositor) -> Option<(Image, Image)> {
    compositor.with(|state| {
        KEPT.with(|kept| {
            let mut kept = kept.borrow_mut();
            if kept.is_none() {
                *kept = Some(Renderer::new(fulcrum_sys::skip::surfaceless_gles()?));
            }
            let renderer = kept.as_mut()?;
            let number = state.outputs()[0].number;
            let cpu = state.render_output(number).unwrap();
            let gpu = crowbar_compositor::render::render_output_offscreen(state, number, renderer).unwrap();
            Some((cpu, gpu))
        })
    })
}

#[test]
fn a_remapped_titlebar_uses_the_new_ink_even_if_the_gpu_never_saw_it_unmap() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut app = compositor.app();
    let window = app
        .open_toplevel("window", "com.crowbaros.Files", (200, 100), 0xff80_0000)
        .unwrap();
    app.roundtrip().unwrap();
    let Some((cpu, gpu)) = both_kept(&compositor) else {
        return;
    };
    assert!(differences(&cpu, &gpu).is_empty());
    app.show(window.surface, None).unwrap();
    app.roundtrip().unwrap();
    let light = r##"{"op":"set_theme","focused":"#0055bb","unfocused":"#778899","background":"#fafafa"}"##;
    assert_eq!(control.ask(light), r#"{"reply":"ok"}"#);
    app.request(
        window.surface,
        fulcrum_wire::protocol::wayland::wl_surface::Request::Commit,
    )
    .unwrap();
    app.roundtrip().unwrap();
    app.redraw(&window, (200, 100), 0xff80_0000).unwrap();
    app.roundtrip().unwrap();
    let (cpu, gpu) = both_kept(&compositor).unwrap();
    let found = differences(&cpu, &gpu);
    assert!(
        found.is_empty(),
        "{} different pixels, first at {:?}",
        found.len(),
        found.first()
    );
}

#[test]
fn a_texture_is_uploaded_again_when_its_surface_changes() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("window", "test.change", (120, 80), 0xff80_0000)
        .unwrap();
    client.roundtrip().unwrap();
    let Some((_, before)) = both_kept(&compositor) else {
        return;
    };
    assert_eq!(before.pixel(100, 100), Some(0xff80_0000));

    client.redraw(&window, (120, 80), 0xff00_8000).unwrap();
    client.roundtrip().unwrap();
    let (cpu, gpu) = both_kept(&compositor).unwrap();

    assert_eq!(gpu.pixel(100, 100), Some(0xff00_8000), "the old texture was drawn");
    assert!(differences(&cpu, &gpu).is_empty());
}

#[test]
fn only_what_a_client_damaged_is_uploaded_again() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("window", "test.patch", (120, 80), 0xff80_0000)
        .unwrap();
    client.roundtrip().unwrap();
    if both_kept(&compositor).is_none() {
        return;
    }
    let buffer = client.shm_buffer((120, 80), 0xff00_8000).unwrap();
    client
        .request(
            window.surface,
            fulcrum_wire::protocol::wayland::wl_surface::Request::Attach {
                buffer: Some(fulcrum_wire::ObjectId(buffer.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .request(
            window.surface,
            fulcrum_wire::protocol::wayland::wl_surface::Request::DamageBuffer {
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
            fulcrum_wire::protocol::wayland::wl_surface::Request::Commit,
        )
        .unwrap();
    client.roundtrip().unwrap();

    let (_, gpu) = both_kept(&compositor).unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    assert_eq!(gpu.pixel(at.x + 15, at.y + 15), Some(0xff00_8000), "the patch");
    // Attaching all-green while damaging only a patch leaves the rest at the old texture.
    assert_eq!(
        gpu.pixel(at.x + 60, at.y + 60),
        Some(0xff80_0000),
        "the rest was uploaded"
    );
}

#[test]
fn frame_materials_and_shadows_match_on_the_gpu_across_changes_of_focus_and_style() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut app = compositor.app();
    for name in ["one", "two"] {
        app.open_toplevel(name, "org.example.Frame", (200, 100), 0xff80_0000)
            .unwrap();
    }
    app.roundtrip().unwrap();
    for request in [
        include_str!("../fixtures/shell-control/set_frame_style.request.json"),
        r##"{"op":"set_frame_style","version":1,"focused":"#1144ee","unfocused":"#555555",
             "background":"#eeeeee","border":0,"radius":14,"shadow":12,"opacity":100}"##,
        r##"{"op":"set_frame_style","version":1,"focused":"#eeff11","unfocused":"#555555",
             "background":"#262626","border":2,"radius":0,"shadow":4,"opacity":100}"##,
        include_str!("../fixtures/shell-control/set_theme.request.json"),
    ] {
        assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
        for pos in [(60, 60), (265, 170)] {
            compositor.click(pos.0, pos.1);
            let Some((cpu, gpu)) = both_kept(&compositor) else {
                return;
            };
            let found = differences(&cpu, &gpu);
            assert!(
                found.is_empty(),
                "{} pixels, first {:?}, {request}",
                found.len(),
                found.first()
            );
        }
    }
}

#[test]
fn frame_materials_at_each_output_scale_keep_the_titlebar_out_of_the_client() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut app = compositor.app();
    app.open_toplevel("work", "org.example.Work", (200, 100), 0xff80_0000)
        .unwrap();
    app.roundtrip().unwrap();
    let request = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
    for scale in (120..=360).step_by(30) {
        let window = compositor.with(move |state| {
            state.set_output_scale(state.outputs()[0].number, scale).unwrap();
            state.window_rects()[0]
        });
        let Some((cpu, gpu)) = both_kept(&compositor) else {
            return;
        };
        let pixel = |n: i32| (n * scale as i32 + 60) / 120;
        let x = pixel(window.x);
        let y = pixel(window.y);
        assert_eq!(cpu.pixel(x, y), Some(0xff80_0000));
        assert_eq!(cpu.pixel(x, y - 1), Some(0xff21_262c));
        assert_eq!(cpu.pixel(x - 1, y), Some(0xff49_d7e8));
        let icon_x = pixel(window.x + 10)..pixel(window.x + 26);
        let icon_y = pixel(window.y - 23)..pixel(window.y - 7);
        let mismatches = differences(&cpu, &gpu);
        for (x, y, a, b) in mismatches {
            assert!(
                icon_x.contains(&x) && icon_y.contains(&y),
                "scale {scale}, ({x},{y}): {a:#x} vs {b:#x}"
            );
        }
    }
}
