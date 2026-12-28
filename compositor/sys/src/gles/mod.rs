//! The GLES renderer's GPU half: an EGL display and context, textures from a
//! client's shared memory or dma-bufs, targets to draw into, and the draws.
//!
//! EGL and GLES are opened at run time (see `dl.rs`). There is one context,
//! made current on the thread that made it and never on another: [`Gles`] is
//! neither `Send` nor `Sync`, and every texture and target holds the context
//! it belongs to. The compositor decides what to draw where; this module only
//! draws it.
//!
//! Coordinates are pixels with the origin at the top left. A target's row 0
//! is the top row, as the display scans it out, so nothing is flipped: GL's
//! y = 0 is row 0 of the target's memory.

mod context;
mod ffi;
mod frame;
mod resources;

pub use context::{DmabufFormat, Gles};
pub use frame::{Frame, Rect};
pub use resources::{Dmabuf, DmabufPlane, Target, Texture};

#[cfg(test)]
mod tests {
    use std::{os::fd::OwnedFd, rc::Rc};

    use super::*;
    use crate::gbm;

    /// Mesa's surfaceless platform draws with its software renderer where
    /// there is no GPU, so these run on CI. Where EGL cannot be loaded at
    /// all, they are skipped, unless `FULCRUM_REQUIRE_EGL` says it must.
    fn gles() -> Option<Gles> {
        crate::skip::surfaceless_gles()
    }

    #[test]
    fn readback_rejects_invalid_rectangles_without_spoiling_the_next_read() {
        let Some(gles) = gles() else { return };
        let target = gles.offscreen(4, 3).unwrap();
        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 4, 3), 0xfa12_5678);
        for rect in [(0, 0, -1, 2), (0, 0, 2, -1), (0, 0, 0, 3)] {
            assert!(frame.read(rect).is_empty());
        }
        assert_eq!(frame.read((0, 0, 4, 3)), [0xfa12_5678; 12]);
        assert_eq!(frame.read((-1, 0, 2, 2)), [0; 4]);
    }

    #[test]
    fn readback_reuses_storage_and_preserves_argb_with_either_format() {
        for force_rgba in [false, true] {
            let Some(mut gles) = gles() else { return };
            if force_rgba {
                Rc::get_mut(&mut gles.0).unwrap().read_bgra = false;
            }
            let target = gles.offscreen(4, 3).unwrap();
            assert!(gles.offscreen(-1, 1).is_err());
            let mut frame = gles.frame(&target);
            frame.clear((0, 0, 4, 3), 0xfa12_5678);
            let pixels = vec![u32::MAX; 12];
            let address = pixels.as_ptr();
            let pixels = frame.read_reusing((0, 0, 4, 3), pixels);
            assert_eq!(pixels.as_ptr(), address);
            assert_eq!(pixels, [0xfa12_5678; 12]);
            frame.clear((1, 0, 2, 2), 0xb51a_3521);
            let pixels = frame.read_reusing((1, 0, 2, 2), pixels);
            assert_eq!(pixels, [0xb51a_3521; 4]);
            let pixels = frame.read_reusing((0, 0, 4, 3), pixels);
            assert_eq!(pixels.as_ptr(), address);
            assert_eq!(pixels[1], 0xb51a_3521);
            assert_eq!(pixels[11], 0xfa12_5678);
            let pixels = frame.read_reusing((1, 0, 4, 3), pixels);
            assert_eq!(pixels, [0; 12]);
            assert!(gles.offscreen(0, 0).is_err());
            assert_eq!(frame.read_reusing((0, 0, 4, 3), vec![u32::MAX; 12]), [0; 12]);
        }
    }

    #[test]
    fn a_shared_memory_texture_draws_its_own_colours_where_it_is_put() {
        let Some(gles) = gles() else { return };
        let pixels: Vec<u32> = (0..4 * 4)
            .map(|index| if index < 8 { 0xffff_0000 } else { 0xff00_00ff })
            .collect();
        let texture = gles.upload(4, 4, &pixels).unwrap();
        let target = gles.offscreen(16, 16).unwrap();

        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 16, 16), 0xff00_ff00);
        frame.draw(&texture, (0.0, 0.0, 4.0, 4.0), (4, 4, 8, 8), (0, 0, 16, 16), false, 1.0);
        let read = frame.read((0, 0, 16, 16));
        frame.finish();

        let at = |x: usize, y: usize| read[y * 16 + x];
        assert_eq!(at(0, 0), 0xff00_ff00, "the clear colour around it");
        assert_eq!(at(6, 5), 0xffff_0000, "the top half, at the top");
        assert_eq!(at(6, 10), 0xff00_00ff, "the bottom half, below");
        assert_eq!(at(12, 12), 0xff00_ff00);
    }

    #[test]
    fn a_draw_stays_inside_its_clip_and_blends_premultiplied() {
        let Some(gles) = gles() else { return };
        let texture = gles.upload(1, 1, &[0x8080_8080]).unwrap();
        let target = gles.offscreen(8, 8).unwrap();

        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 8, 8), 0xff00_0000);
        frame.draw(&texture, (0.0, 0.0, 1.0, 1.0), (0, 0, 8, 8), (0, 0, 4, 8), false, 1.0);
        let read = frame.read((0, 0, 8, 8));
        frame.finish();

        let grey = read[0];
        assert!(
            (0x7f..=0x81).contains(&((grey >> 16) & 0xff)),
            "white at half over black is half grey: {grey:#010x}"
        );
        assert_eq!(read[5], 0xff00_0000, "outside the clip nothing is drawn");
    }

    #[test]
    fn an_update_replaces_only_its_rectangle() {
        let Some(gles) = gles() else { return };
        let texture = gles.upload(4, 4, &[0xff00_0000; 16]).unwrap();
        gles.update(&texture, &[0xffff_ffff; 16], 4, (1, 1, 2, 2));
        let target = gles.offscreen(4, 4).unwrap();

        let mut frame = gles.frame(&target);
        frame.draw(&texture, (0.0, 0.0, 4.0, 4.0), (0, 0, 4, 4), (0, 0, 4, 4), true, 1.0);
        let read = frame.read((0, 0, 4, 4));
        frame.finish();

        assert_eq!(read[0], 0xff00_0000);
        assert_eq!(read[5], 0xffff_ffff);
        assert_eq!(read[10], 0xffff_ffff);
        assert_eq!(read[15], 0xff00_0000);
    }

    #[test]
    fn ending_one_context_leaves_another_on_the_same_display_drawing() {
        let Some(first) = gles() else { return };
        let Some(second) = gles() else { return };
        let kept = second.upload(1, 1, &[0xff20_40c0]).unwrap();
        drop(first);

        let made_after = second.upload(1, 1, &[0xffc0_4020]).unwrap();

        assert_eq!(shown(&second, &kept)[9], 0xff20_40c0);
        assert_eq!(shown(&second, &made_after)[9], 0xffc0_4020);
    }

    const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");

    /// Reads back what a texture shows, drawn opaque onto 8x8.
    fn shown(gles: &Gles, texture: &Texture) -> Vec<u32> {
        let target = gles.offscreen(8, 8).unwrap();
        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 8, 8), 0xff00_0000);
        let size = (texture.width as f32, texture.height as f32);
        frame.draw(
            texture,
            (0.0, 0.0, size.0, size.1),
            (0, 0, 8, 8),
            (0, 0, 8, 8),
            true,
            1.0,
        );
        let read = frame.read((0, 0, 8, 8));
        frame.finish();
        read
    }

    #[test]
    fn a_linear_dma_buf_in_shared_memory_shows_its_own_colours() {
        let Some(gles) = gles() else { return };
        let supported = gles
            .dmabuf_formats()
            .iter()
            .any(|format| format.format == XRGB8888 && format.modifier == 0);
        if !supported {
            crate::skip::skipped("EGL imports no linear XR24 dma-bufs");
            return;
        }
        let fd = rustix::fs::memfd_create("dmabuf", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let bytes: Vec<u8> = std::iter::repeat_n(0xff20_40c0u32.to_le_bytes(), 8 * 8)
            .flatten()
            .collect();
        rustix::io::write(&fd, &bytes).unwrap();
        let dmabuf = Dmabuf {
            width: 8,
            height: 8,
            format: XRGB8888,
            modifier: 0,
            planes: vec![DmabufPlane {
                fd,
                offset: 0,
                stride: 32,
            }],
        };
        let texture = match gles.import(&dmabuf) {
            Ok(texture) => texture,
            Err(error) => {
                crate::skip::skipped(format_args!("EGL takes no memfd as a dma-buf ({error})"));
                return;
            }
        };
        assert_eq!(shown(&gles, &texture)[9], 0xff20_40c0);
    }

    /// A render node's GPU, through GBM.
    fn gpu() -> Option<(gbm::Device, Gles)> {
        let path = std::fs::read_dir("/dev/dri")
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
            })?;
        let fd: OwnedFd = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .ok()?
            .into();
        let device = gbm::Device::new(fd).ok()?;
        let gles = Gles::on_gbm(&device).ok()?;
        Some((device, gles))
    }

    #[test]
    fn a_buffer_in_the_gpus_own_layout_shows_what_was_drawn_into_it() {
        let Some((device, gles)) = gpu() else {
            crate::skip::skipped("no GPU");
            return;
        };
        let modifiers: Vec<u64> = gles
            .dmabuf_formats()
            .iter()
            .filter(|format| format.format == XRGB8888 && !format.external_only)
            .map(|format| format.modifier)
            .collect();
        let buffer = device
            .create_buffer(8, 8, XRGB8888, &modifiers, gbm::USE_RENDERING)
            .unwrap();
        let dmabuf = || Dmabuf {
            width: 8,
            height: 8,
            format: XRGB8888,
            modifier: buffer.modifier(),
            planes: buffer
                .planes()
                .iter()
                .enumerate()
                .map(|(index, plane)| DmabufPlane {
                    fd: buffer.export(index).unwrap(),
                    offset: plane.offset,
                    stride: plane.stride,
                })
                .collect(),
        };
        eprintln!("modifier {:#x}, {} planes", buffer.modifier(), buffer.planes().len());
        let target = gles.target(&dmabuf()).unwrap();
        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 8, 8), 0xff20_40c0);
        frame.finish();

        let texture = gles.import(&dmabuf()).unwrap();

        assert_eq!(shown(&gles, &texture)[9], 0xff20_40c0);
    }

    #[test]
    fn target_from_texture_draws_straight_into_imported_dmabuf() {
        let Some((device, gles)) = gpu() else {
            crate::skip::skipped("no GPU");
            return;
        };
        let modifiers: Vec<u64> = gles
            .dmabuf_formats()
            .iter()
            .filter(|format| format.format == XRGB8888 && !format.external_only)
            .map(|format| format.modifier)
            .collect();
        let buffer = device
            .create_buffer(8, 8, XRGB8888, &modifiers, gbm::USE_RENDERING)
            .unwrap();
        let dmabuf = || Dmabuf {
            width: 8,
            height: 8,
            format: XRGB8888,
            modifier: buffer.modifier(),
            planes: buffer
                .planes()
                .iter()
                .enumerate()
                .map(|(index, plane)| DmabufPlane {
                    fd: buffer.export(index).unwrap(),
                    offset: plane.offset,
                    stride: plane.stride,
                })
                .collect(),
        };
        let texture = Rc::new(gles.import(&dmabuf()).unwrap());
        let target = gles.target_from_texture(&texture).unwrap();
        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 8, 8), 0xffc0_4020);
        frame.finish();
        drop(target);

        let verify = gles.import(&dmabuf()).unwrap();
        assert_eq!(shown(&gles, &verify)[9], 0xffc0_4020);
    }

    #[test]
    fn flush_fence_signals_and_preserves_rendered_pixels() {
        let Some(gles) = gpu().map(|(_, gles)| gles).or_else(gles) else {
            return;
        };
        let target = gles.offscreen(8, 8).unwrap();
        let mut frame = gles.frame(&target);
        frame.clear((0, 0, 8, 8), 0xff20_c040);
        let fence = frame.flush_fence();
        if let Some(fence) = fence {
            let flags = rustix::io::fcntl_getfd(&fence).unwrap();
            assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
            crate::dmabuf::wait_sync_file(std::os::fd::AsFd::as_fd(&fence)).unwrap();
            assert!(crate::dmabuf::sync_file_ready(std::os::fd::AsFd::as_fd(&fence)));
        } else {
            assert!(!gles.supports_native_fence());
        }
        let reader = gles.frame(&target);
        let read = reader.read((0, 0, 8, 8));
        reader.finish();
        assert_eq!(read[0], 0xff20_c040);
    }
}
