// SPDX-License-Identifier: MIT

use crowbar_theme::cursor::Family;
use crowbar_ui::CursorShape;
use gpui::{DevicePixels, SvgRenderer, SvgSize, size};
use std::{collections::BTreeMap, fs, io, path::Path, sync::Arc};

const SIDE: i32 = 144;

fn directory() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../compositor/assets/cursors"))
}

fn raster(renderer: &SvgRenderer, drawing: &str) -> gpui::Result<Vec<u8>> {
    let side = DevicePixels(SIDE);
    let svg = renderer.parse_svg(drawing.as_bytes())?;
    let image = renderer.render_parsed(&svg, SvgSize::ExactSize(size(side, side)))?;
    let pixels = image
        .as_bytes(0)
        .filter(|bytes| bytes.len() == (SIDE * SIDE * 4) as usize)
        .ok_or_else(|| io::Error::other("Invalid cursor image"))?;
    Ok(pixels.to_vec())
}

fn masks() -> gpui::Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let renderer = SvgRenderer::new(Arc::new(()));
    let palette = Family::ALL
        .into_iter()
        .flat_map(CursorShape::inks)
        .flat_map(|ink| {
            let [_, r, g, b] = ink.to_be_bytes();
            [r, g, b]
        })
        .collect();
    files.insert("inks.rgb".into(), palette);
    for &shape in CursorShape::ALL {
        let pixels = raster(&renderer, &shape.paint([0xff0000, 0x00ff00, 0x0000ff]))?;
        let mut bytes = Vec::from(shape.hotspot());
        for &[blue, green, _, alpha] in pixels.as_chunks::<4>().0 {
            let coverage = |v| ((u16::from(v) * u16::from(alpha) + 127) / 255) as u8;
            let body = coverage(green);
            let detail = coverage(blue).min(alpha - body);
            bytes.extend_from_slice(&[alpha - body - detail, body, detail]);
        }
        files.insert(format!("{}.mask", shape.name()), bytes);
    }
    Ok(files)
}

fn main() -> gpui::Result<()> {
    fs::create_dir_all(directory())?;
    for (name, bytes) in masks()? {
        fs::write(directory().join(name), bytes)?;
    }
    Ok(())
}

#[test]
fn the_compositor_masks_match_every_family_in_the_preview() -> gpui::Result<()> {
    let expected = masks()?;
    assert_eq!(fs::read_dir(directory())?.count(), expected.len());
    for (name, bytes) in &expected {
        assert!(fs::read(directory().join(name))? == *bytes, "Regenerate {name}");
    }
    let renderer = SvgRenderer::new(Arc::new(()));
    for &shape in CursorShape::ALL {
        let mask = &expected[&format!("{}.mask", shape.name())][2..];
        let [x, y] = shape.hotspot();
        assert!(x < 24 && y < 24);
        assert!(mask.contains(&255), "{shape:?}");
        for family in Family::ALL {
            let drawing = raster(&renderer, &shape.paint(CursorShape::inks(family)))?;
            let inks = CursorShape::inks(family);
            for (p, layers) in drawing.as_chunks::<4>().0.iter().zip(mask.as_chunks::<3>().0) {
                let alpha = layers.iter().copied().map(u32::from).sum::<u32>();
                assert_eq!(alpha, u32::from(p[3]));
                for (channel, &color) in p[..3].iter().enumerate() {
                    let sum = layers
                        .iter()
                        .zip(inks)
                        .map(|(layer, ink)| u32::from(*layer) * ((ink >> (channel * 8)) & 255))
                        .sum::<u32>();
                    let delta = sum.abs_diff(u32::from(color) * alpha);
                    assert!(delta <= 4 * 255, "{shape:?} {family:?} {p:?} {layers:?}");
                }
            }
        }
    }
    Ok(())
}
