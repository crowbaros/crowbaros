// SPDX-License-Identifier: MIT

use gpui::{Bounds, Div, Role, canvas, div, fill, point, prelude::*, px, rgb, size};
use qrcode::{Color, QrCode};
use std::sync::Arc;

const QUIET_ZONE: usize = 4;
const SIDE: f32 = 228.;

#[derive(Clone)]
pub(super) struct PairingQr {
    width: usize,
    modules: Arc<[Color]>,
}

pub(super) fn image(link: &str) -> Option<PairingQr> {
    let code = QrCode::new(link).ok()?;
    Some(PairingQr {
        width: code.width(),
        modules: code.into_colors().into(),
    })
}

impl PairingQr {
    fn dark_runs(&self, side: usize, mut paint: impl FnMut(usize, usize, usize, usize)) {
        let step = side / (self.width + 2 * QUIET_ZONE);
        if step == 0 {
            return;
        }
        let inset = (side - step * self.width) / 2;
        for (y, row) in self.modules.chunks_exact(self.width).enumerate() {
            let mut x = inset;
            for run in row.chunk_by(|a, b| a == b) {
                let width = step * run.len();
                if run[0] == Color::Dark {
                    paint(x, inset + y * step, width, step);
                }
                x += width;
            }
        }
    }
}

pub(super) fn render(qr: &PairingQr) -> Div {
    let code = qr.clone();
    let picture = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            let left = (f32::from(bounds.origin.x) * scale).round();
            let top = (f32::from(bounds.origin.y) * scale).round();
            let side = f32::from(bounds.size.width.min(bounds.size.height)) * scale;
            code.dark_runs(side as usize, |x, y, width, height| {
                let origin = point(px((left + x as f32) / scale), px((top + y as f32) / scale));
                let extent = size(px(width as f32 / scale), px(height as f32 / scale));
                window.paint_quad(fill(Bounds::new(origin, extent), rgb(0x000000)));
            });
        },
    );
    div()
        .flex_none()
        .self_start()
        .w_full()
        .max_w(px(SIDE))
        .max_h(px(SIDE))
        .aspect_square()
        .child(
            div()
                .id("remote-pairing-qr")
                .role(Role::Image)
                .aria_label("Pairing QR code")
                .size_full()
                .bg(rgb(0xffffff))
                .child(picture.size_full()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_qr_matches_the_pairing_link_with_four_white_modules_on_every_side() {
        let link = "crowbar://pair?host=https%3A%2F%2Fdesktop.example.org%3A8443&code=a-sample_pairing_code";
        let code = image(link).unwrap();
        let expected = QrCode::new(link).unwrap();
        let width = expected.width();
        let expected = expected.into_colors();
        for side in (width + 8)..=456 {
            let step = side / (width + 8);
            let inset = (side - width * step) / 2;
            let mut cells = vec![Color::Light; width * width];
            code.dark_runs(side, |x, y, w, h| {
                assert!(x >= 4 * step && y >= 4 * step);
                assert!(x + w + 4 * step <= side && y + h + 4 * step <= side);
                assert_eq!((h, w % step, (x - inset) % step, (y - inset) % step), (step, 0, 0, 0));
                let start = (y - inset) / step * width + (x - inset) / step;
                cells[start..start + w / step].fill(Color::Dark);
            });
            assert_eq!(cells, expected);
        }
    }
}
