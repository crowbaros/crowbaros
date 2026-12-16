// SPDX-License-Identifier: MIT

use crowbar_theme::icons::Treatment;
use crowbar_ui::Icon;
use gpui::{DevicePixels, SvgRenderer, SvgSize, size};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    sync::Arc,
};

fn window_symbols() -> gpui::Result<BTreeMap<String, String>> {
    Ok(serde_json::from_str(include_str!(
        "../../../compositor/tests/fixtures/app-ids/window-icons.json"
    ))?)
}

fn masks() -> gpui::Result<BTreeMap<String, Vec<u8>>> {
    let mut symbols: BTreeSet<_> = window_symbols()?.into_values().collect();
    symbols.insert(Icon::Application.name().into());
    let renderer = SvgRenderer::new(Arc::new(()));
    let side = DevicePixels(16);
    let mut result = BTreeMap::new();
    for name in symbols {
        let icon = Icon::ALL
            .iter()
            .find(|icon| icon.name() == name)
            .ok_or_else(|| io::Error::other(format!("unknown window symbol {name}")))?;
        let mut mask = Vec::with_capacity(768);
        for treatment in [Treatment::Outline, Treatment::Solid, Treatment::Duotone] {
            let svg = renderer.parse_svg(icon.svg(treatment))?;
            let image = renderer.render_parsed(&svg, SvgSize::ExactSize(size(side, side)))?;
            let pixels = image
                .as_bytes(0)
                .filter(|pixels| pixels.len() == 16 * 16 * 4)
                .ok_or_else(|| io::Error::other(format!("invalid pixels for {name}")))?;
            mask.extend(pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[3]));
        }
        result.insert(format!("{name}.alpha"), mask);
    }
    Ok(result)
}

fn destination() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../compositor/assets/icons"))
}

fn desktop_directory() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../base/desktop/icons"))
}

fn desktop_icons() -> gpui::Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for (id, name) in window_symbols()? {
        let Some(icon) = Icon::native(&format!("{id}.desktop")) else {
            continue;
        };
        if id == "com.crowbaros.LeverSettings" {
            continue;
        }
        if icon.name() != name {
            return Err(io::Error::other(format!("window and desktop disagree on {id}")).into());
        }
        let drawing = std::str::from_utf8(icon.svg(Treatment::Outline))?
            .trim()
            .split_once('>')
            .and_then(|(_, body)| body.strip_suffix("</svg>"))
            .ok_or_else(|| io::Error::other(format!("missing SVG root for {id}")))?
            .trim()
            .replace("#000", "#49D7E8");
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 32 32">
  <rect width="32" height="32" rx="7" fill="#080D12"/>
  <g transform="translate(4 4)" fill="#49D7E8" stroke-linecap="round" stroke-linejoin="round">
    {drawing}
  </g>
</svg>
"##
        );
        files.insert(format!("{id}.svg"), svg);
    }
    Ok(files)
}

fn main() -> gpui::Result<()> {
    fs::create_dir_all(destination())?;
    for (file, mask) in masks()? {
        fs::write(destination().join(file), mask)?;
    }
    fs::create_dir_all(desktop_directory())?;
    for (file, svg) in desktop_icons()? {
        fs::write(desktop_directory().join(file), svg)?;
    }
    Ok(())
}

#[test]
fn titlebar_masks_match_the_shared_family_pixel_for_pixel() -> gpui::Result<()> {
    let expected = masks()?;
    for (file, mask) in &expected {
        let bytes = fs::read(destination().join(file))?;
        assert!(bytes == *mask, "{file} differs from the shared artwork");
    }
    assert_eq!(fs::read_dir(destination())?.count(), expected.len());
    Ok(())
}

#[test]
fn native_desktop_entries_use_the_same_silhouettes_as_the_shell() -> gpui::Result<()> {
    let renderer = SvgRenderer::new(Arc::new(()));
    let expected = desktop_icons()?;
    assert!(!expected.is_empty());
    let side = DevicePixels(64);
    for (file, drawing) in &expected {
        let svg = fs::read_to_string(desktop_directory().join(file))?;
        assert_eq!(svg.matches("<svg").count(), 1, "{file} needs a single SVG viewport");
        assert_eq!(svg, *drawing, "{file}");
        let icon = renderer.parse_svg(svg.as_bytes())?;
        let image = renderer.render_parsed(&icon, SvgSize::ExactSize(size(side, side)))?;
        let pixels = image.as_bytes(0).unwrap().as_chunks::<4>().0;
        let id = file.replace(".svg", ".desktop");
        let source = Icon::native(&id).unwrap();
        let shape = renderer.parse_svg(source.svg(Treatment::Outline))?;
        let inner = DevicePixels(48);
        let symbol = renderer.render_parsed(&shape, SvgSize::ExactSize(size(inner, inner)))?;
        for (index, pixel) in symbol.as_bytes(0).unwrap().as_chunks::<4>().0.iter().enumerate() {
            let green = pixels[(index / 48 + 8) * 64 + index % 48 + 8][1];
            let expected = 13 + u16::from(pixel[3]) * (215 - 13) / 255;
            assert!(
                u16::from(green).abs_diff(expected) <= 3,
                "{file} pixel {index}: {green} != {expected}"
            );
        }
        assert_eq!(pixels[0][3], 0);
    }
    assert_eq!(fs::read_dir(desktop_directory())?.count(), expected.len());
    Ok(())
}
