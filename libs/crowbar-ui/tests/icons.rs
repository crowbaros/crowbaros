// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ActiveTheme, builtin_themes, contrast_ratio,
    icons::{FolderColor, Treatment},
    mix,
};
use crowbar_ui::{Icon, UiPalette};
use gpui::{DevicePixels, SvgRenderer, SvgSize, size};
use std::sync::Arc;

fn alpha(renderer: &SvgRenderer, glyph: Icon, treatment: Treatment, width: i32) -> gpui::Result<Vec<u8>> {
    let svg = renderer.parse_svg(glyph.svg(treatment))?;
    let side = DevicePixels(width);
    let frame = renderer.render_parsed(&svg, SvgSize::ExactSize(size(side, side)))?;
    Ok(frame
        .as_bytes(0)
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3])
        .collect())
}

#[test]
fn every_bundled_symbol_rasterizes_at_small_sizes_in_all_three_treatments() -> gpui::Result<()> {
    let renderer = SvgRenderer::new(Arc::new(()));
    for &glyph in Icon::ALL {
        for width in [12, 16, 24] {
            let mut masks = Vec::new();
            for treatment in Treatment::ALL {
                let pixels = alpha(&renderer, glyph, treatment, width)?;
                assert!(
                    pixels.iter().filter(|a| **a >= 100).count() >= width as usize / 2,
                    "{glyph:?} {treatment:?} at {width}"
                );
                assert!(!masks.contains(&pixels), "identical {glyph:?} {treatment:?} at {width}");
                masks.push(pixels);
            }
        }
    }
    Ok(())
}

#[test]
fn status_changes_retain_a_readable_shape_without_any_color() -> gpui::Result<()> {
    let renderer = SvgRenderer::new(Arc::new(()));
    for (on, off) in [
        (Icon::Volume, Icon::Muted),
        (Icon::Microphone, Icon::MicrophoneOff),
        (Icon::Wifi, Icon::WifiOff),
        (Icon::Bluetooth, Icon::BluetoothOff),
        (Icon::Clock, Icon::Check),
        (Icon::Clock, Icon::Pause),
        (Icon::Pause, Icon::Check),
        (Icon::Folder, Icon::FolderPlus),
        (Icon::Plus, Icon::Minus),
        (Icon::ArrowUp, Icon::ArrowDown),
        (Icon::Favorite, Icon::Check),
        (Icon::Refresh, Icon::Reboot),
    ] {
        for treatment in Treatment::ALL {
            for width in [13, 16] {
                let a = alpha(&renderer, on, treatment, width)?;
                let b = alpha(&renderer, off, treatment, width)?;
                let changed = a.iter().zip(b).filter(|(x, y)| x.abs_diff(*y) >= 80).count();
                assert!(
                    changed >= width as usize / 2,
                    "{on:?} and {off:?}, {treatment:?} at {width}: {changed}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn the_folder_ink_contrasts_on_plain_and_selected_rows_across_all_palettes() {
    for design in builtin_themes() {
        let mut active = ActiveTheme::from_theme(design, false, None);
        for choice in FolderColor::ALL {
            active.icons.adjustment.folder = Some(choice);
            active.icons.adjustment.treatment = Some(Treatment::Duotone);
            for studio in [false, true] {
                active.studio = studio;
                let p = UiPalette::from_active(&active);
                assert_eq!(p.icons.treatment, Treatment::Duotone);
                if studio {
                    let [_, r, g, b] = p.icons.folder.to_be_bytes();
                    assert_eq!((r, g), (g, b));
                }
                for bg in [p.canvas, p.surface, p.surface_elevated] {
                    for surface in [bg, mix(bg, p.focus, f64::from(0x24) / 255.)] {
                        let ratio = contrast_ratio(p.icons.folder, surface);
                        assert!(ratio >= 3., "{} {choice:?} {studio} {ratio}", active.theme_id);
                    }
                }
            }
        }
    }
}

#[test]
fn desktop_identity_is_exact_and_missing_apps_keep_a_recognizable_window() -> gpui::Result<()> {
    for (id, glyph) in [
        ("Files", Icon::Folder),
        ("Calc", Icon::Calculator),
        ("Monitor", Icon::Monitor),
        ("Software", Icon::Package),
        ("Editor", Icon::Pencil),
        ("Viewer", Icon::Image),
        ("StudioSettings", Icon::Settings),
        ("ThemeStudio", Icon::Palette),
    ] {
        assert_eq!(Icon::native(&format!("com.crowbaros.{id}.desktop")), Some(glyph));
        assert_eq!(Icon::native(&format!("org.example.{id}.desktop")), None);
    }
    for id in [
        "com.crowbaros.Agent.desktop",
        "org.example.App.desktop",
        "custom.svg",
        "",
    ] {
        assert_eq!(Icon::native(id), None);
    }
    let renderer = SvgRenderer::new(Arc::new(()));
    for treatment in Treatment::ALL {
        let mask = alpha(&renderer, Icon::Application, treatment, 16)?;
        for row in mask.as_chunks::<16>().0.iter().take(13).skip(3) {
            assert!(
                row[..4].iter().any(|&v| v > 128) && row[12..].iter().any(|&v| v > 128),
                "{treatment:?} {row:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn each_catalog_symbol_has_a_source_and_exactly_three_assets() {
    use std::collections::BTreeSet;
    let sources = include_str!("../assets/icons/README.md");
    let listed = sources
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .collect::<Vec<_>>();
    let catalog = Icon::ALL.iter().map(|icon| icon.name()).collect::<BTreeSet<_>>();
    assert_eq!(catalog.len(), Icon::ALL.len());
    assert_eq!(listed.len(), catalog.len());
    assert_eq!(listed.into_iter().collect::<BTreeSet<_>>(), catalog);
    let files = catalog
        .iter()
        .map(|name| format!("{name}.svg"))
        .collect::<BTreeSet<_>>();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
    for dir in ["outline", "solid", "duotone"] {
        let actual = std::fs::read_dir(root.join(dir))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, files, "{dir}");
    }
}
