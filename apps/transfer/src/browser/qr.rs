// SPDX-License-Identifier: MIT

use crowbar_protocol::transfer::BrowserUrl;
use gpui::{Bounds, Div, canvas, div, fill, point, prelude::*, px, rgb, size};
use qrcode::{Color, QrCode};
use std::sync::Arc;

const QUIET: usize = 4;
const SIDE: f32 = 228.0;

#[derive(Clone)]
pub(super) struct Code {
    width: usize,
    runs: Arc<[Run]>,
}

struct Run {
    x: usize,
    y: usize,
    length: usize,
}

impl Code {
    pub(super) fn encode(url: &BrowserUrl) -> Result<Self, String> {
        let matrix = QrCode::new(url.0.as_bytes()).map_err(|_| "Could not encode the Browser Drop link.")?;
        let width = matrix.width();
        let mut runs = Vec::new();
        for y in 0..width {
            let mut x = 0;
            while x < width {
                if matrix[(x, y)] == Color::Light {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < width && matrix[(x, y)] == Color::Dark {
                    x += 1;
                }
                runs.push(Run {
                    x: start,
                    y,
                    length: x - start,
                });
            }
        }
        Ok(Self {
            width,
            runs: runs.into(),
        })
    }

    fn dimensions(&self, side: f32) -> (f32, f32) {
        let step = (side / (self.width + 2 * QUIET) as f32).floor();
        let inset = ((side - step * self.width as f32) / 2.).floor();
        (step, inset)
    }

    pub(super) fn render(&self) -> Div {
        let code = self.clone();
        div().flex_none().size(px(SIDE)).bg(rgb(0xffffff)).child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let scale = window.scale_factor();
                    let (step, inset) = code.dimensions((f32::from(bounds.size.width) * scale).floor());
                    let origin = |p: gpui::Pixels| (f32::from(p) * scale).round() + inset;
                    let x = origin(bounds.origin.x);
                    let y = origin(bounds.origin.y);
                    for run in code.runs.iter() {
                        let left = px((x + run.x as f32 * step) / scale);
                        let top = px((y + run.y as f32 * step) / scale);
                        let width = px(step * run.length as f32 / scale);
                        let bounds = Bounds::new(point(left, top), size(width, px(step / scale)));
                        window.paint_quad(fill(bounds, rgb(0x000000)));
                    }
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dark_module_survives_run_encoding_and_four_light_modules_surround_the_symbol() {
        for host in ["192.0.2.1", "[2001:db8:ffff:ffff:ffff:ffff:ffff:ffff]"] {
            let url = BrowserUrl(format!("http://{host}:65535/{}", "b".repeat(64)));
            let code = Code::encode(&url).unwrap();
            let mut pixels = vec![Color::Light; code.width * code.width];
            for run in code.runs.iter() {
                assert!(run.x + run.length <= code.width);
                let start = run.y * code.width + run.x;
                pixels[start..start + run.length].fill(Color::Dark);
            }
            assert_eq!(pixels, QrCode::new(url.0.as_bytes()).unwrap().to_colors());
            for side in 228..=912 {
                let (step, inset) = code.dimensions(side as f32);
                assert!(step >= 3. && step.fract().abs() < f32::EPSILON);
                assert!(inset >= QUIET as f32 * step);
                assert!(inset + step * (code.width + QUIET) as f32 <= side as f32);
            }
        }
    }
}
