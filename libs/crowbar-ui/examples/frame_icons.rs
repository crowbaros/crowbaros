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

fn masks() -> gpui::Result<BTreeMap<String, Vec<u8>>> {
    let names: BTreeMap<String, String> = serde_json::from_str(include_str!(
        "../../../compositor/tests/fixtures/app-ids/window-icons.json"
    ))?;
    let mut symbols: BTreeSet<_> = names.into_values().collect();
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

fn main() -> gpui::Result<()> {
    fs::create_dir_all(destination())?;
    for (file, mask) in masks()? {
        fs::write(destination().join(file), mask)?;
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
