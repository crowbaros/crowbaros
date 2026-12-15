// SPDX-License-Identifier: MIT
//! The marks of the harnesses, for every app that shows one: each one's
//! asset and the colour it is drawn in.
//!
//! A mark is an SVG of one fill, which an app draws in the mark's own colour
//! with `gpui::svg()`; a lighter part is that fill at a quarter of its
//! strength. Antigravity's mark is a picture in its own colours, drawn with
//! `gpui::img()`. An app serves the marks by adding [`HarnessMarkAssets`] to
//! its assets, or by asking [`load`] for a path its own assets do not have.

use crate::FONT_MONO;
use crowbar_protocol::lever::HarnessKind;
use crowbar_theme::contrast_fg;
use gpui::{AnyElement, AssetSource, Div, FontWeight, SharedString, div, img, prelude::*, px, rgb, svg};
use std::borrow::Cow;

/// How a mark is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkColour {
    /// One fill, as `0xrrggbb`: `light` on a light theme, `dark` on a dark one.
    Fill { light: u32, dark: u32 },
    /// A picture in its own colours.
    Own,
}

/// A harness's mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HarnessMarkArt {
    /// The harness it is the mark of, as people know it.
    pub name: &'static str,
    /// The path the app's assets serve it at.
    pub path: &'static str,
    pub colour: MarkColour,
    bytes: &'static [u8],
}

impl HarnessMarkArt {
    /// The fill to draw the mark in on a dark or light theme, for a mark of
    /// one fill.
    pub fn fill(&self, dark: bool) -> Option<u32> {
        match self.colour {
            MarkColour::Fill { light, dark: on_dark } => Some(if dark { on_dark } else { light }),
            MarkColour::Own => None,
        }
    }

    fn element(self, size_px: f32, dark: bool) -> AnyElement {
        match self.fill(dark) {
            Some(fill) => svg()
                .path(self.path)
                .size(px(size_px))
                .text_color(rgb(fill))
                .into_any_element(),
            None => img(self.path).size(px(size_px)).into_any_element(),
        }
    }

    /// The mark at the given size, with an optional accent swatch edged in the background colour.
    pub fn icon(self, size_px: f32, dark: bool, badge: Option<u32>, ground: u32) -> Div {
        let swatch = (size_px * 0.4).max(6.0);
        div()
            .relative()
            .flex_none()
            .size(px(size_px))
            .child(self.element(size_px, dark))
            .when_some(badge, |icon, accent| {
                icon.child(
                    div()
                        .absolute()
                        .right(px(-2.0))
                        .bottom(px(-2.0))
                        .size(px(swatch))
                        .rounded(px(1.5))
                        .bg(rgb(accent))
                        .border_1()
                        .border_color(rgb(ground)),
                )
            })
    }
}

const INK: MarkColour = MarkColour::Fill {
    light: 0x0f0f0f,
    dark: 0xf5f5f5,
};

macro_rules! mark {
    ($name:literal, $file:literal, $colour:expr) => {
        HarnessMarkArt {
            name: $name,
            path: concat!("harness-mark/", $file),
            colour: $colour,
            bytes: include_bytes!(concat!("../assets/harness-marks/", $file)),
        }
    };
}

pub const CLAUDE_CODE: HarnessMarkArt = mark!(
    "Claude Code",
    "claude-code.svg",
    MarkColour::Fill {
        light: 0xd97757,
        dark: 0xd97757
    }
);
pub const OPENCODE: HarnessMarkArt = mark!(
    "OpenCode",
    "opencode.svg",
    MarkColour::Fill {
        light: 0x211e1e,
        dark: 0xf1ecec
    }
);
pub const CODEX: HarnessMarkArt = mark!(
    "Codex",
    "codex.svg",
    MarkColour::Fill {
        light: 0x000000,
        dark: 0xffffff
    }
);
pub const GROK_BUILD: HarnessMarkArt = mark!("Grok Build", "grok-build.svg", INK);
pub const ANTIGRAVITY: HarnessMarkArt = mark!("Antigravity", "antigravity.png", MarkColour::Own);
pub const KIRO: HarnessMarkArt = mark!(
    "Kiro",
    "kiro.svg",
    MarkColour::Fill {
        light: 0x9046ff,
        dark: 0x9046ff
    }
);
pub const MUSE_CODE: HarnessMarkArt = mark!(
    "Muse Code",
    "muse.svg",
    MarkColour::Fill {
        light: 0x0081fb,
        dark: 0x0081fb
    }
);
pub const PI: HarnessMarkArt = mark!("Pi", "pi.svg", INK);
pub const FX: HarnessMarkArt = mark!("fx", "fx.svg", INK);
pub const ACP_REGISTRY: HarnessMarkArt = mark!(
    "ACP Registry",
    "acp-registry.svg",
    MarkColour::Fill {
        light: 0x000000,
        dark: 0xffffff
    }
);

/// Every mark CrowbarOS has, whether or not Lever runs its harness yet.
pub const ALL: [HarnessMarkArt; 10] = [
    CLAUDE_CODE,
    OPENCODE,
    CODEX,
    GROK_BUILD,
    ANTIGRAVITY,
    KIRO,
    MUSE_CODE,
    PI,
    FX,
    ACP_REGISTRY,
];

/// The mark of a kind of harness. An Agent Client Protocol command can be any
/// program, so it has none.
pub fn for_kind(kind: HarnessKind) -> Option<HarnessMarkArt> {
    match kind {
        HarnessKind::ClaudeCode => Some(CLAUDE_CODE),
        HarnessKind::Codex => Some(CODEX),
        HarnessKind::OpenCode => Some(OPENCODE),
        HarnessKind::Antigravity => Some(ANTIGRAVITY),
        HarnessKind::Acp => None,
    }
}

/// Default hex accent string for a harness kind.
pub const fn default_accent_for(kind: HarnessKind) -> &'static str {
    kind.default_accent()
}

/// Parse a `#rrggbb` hex accent color string into a 24-bit `0xRRGGBB` value.
pub fn parse_hex_accent(raw: &str) -> Option<u32> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Resolve an accent color for `kind` from an optional `#rrggbb` string, falling back
/// to [`default_accent_for`].
pub fn accent_color_for(kind: HarnessKind, accent: &str) -> u32 {
    parse_hex_accent(accent)
        .or_else(|| parse_hex_accent(default_accent_for(kind)))
        .unwrap_or(0x49d7e8)
}

/// Short monospace monogram shown when a harness kind has no graphical mark.
pub const fn monogram(kind: HarnessKind) -> &'static str {
    kind.monogram()
}

/// Whether another configured harness instance in `others` shares `kind` under a different `id`.
pub fn has_twin<'a>(id: &str, kind: HarnessKind, others: impl IntoIterator<Item = (&'a str, HarnessKind)>) -> bool {
    others
        .into_iter()
        .any(|(other_id, other_kind)| other_id != id && other_kind == kind)
}

/// Render a harness icon at `size_px`, using its SVG/PNG mark when available (with a
/// corner accent swatch edged in `ground` when `twin` is `true`) or a contrasting monogram badge.
pub fn harness_icon(kind: HarnessKind, accent: &str, twin: bool, size_px: f32, ground: u32, dark: bool) -> Div {
    let Some(mark) = for_kind(kind) else {
        let bg = accent_color_for(kind, accent);
        let fg = contrast_fg(bg);
        return div()
            .flex_none()
            .w(px(size_px))
            .h(px(size_px))
            .rounded(px(6.0))
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .font_family(FONT_MONO)
            .text_size(px(if size_px >= 28.0 { 10.0 } else { 9.0 }))
            .font_weight(FontWeight::BOLD)
            .flex()
            .items_center()
            .justify_center()
            .child(monogram(kind));
    };
    mark.icon(size_px, dark, twin.then(|| accent_color_for(kind, accent)), ground)
}

/// The bytes of the mark at `path`.
pub fn load(path: &str) -> Option<&'static [u8]> {
    ALL.iter().find(|mark| mark.path == path).map(|mark| mark.bytes)
}

/// Assets that serve the marks, for an app with no assets of its own.
pub struct HarnessMarkAssets;

impl AssetSource for HarnessMarkAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(load(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ALL
            .iter()
            .filter(|mark| mark.path.starts_with(path))
            .map(|mark| mark.path.into())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mark_is_served_at_its_path_as_what_its_colour_says() {
        for mark in ALL {
            let bytes = load(mark.path).unwrap_or_else(|| panic!("{} is not served", mark.name));
            match mark.colour {
                MarkColour::Fill { .. } => {
                    let svg = std::str::from_utf8(bytes).unwrap();
                    assert!(svg.starts_with("<svg"), "{}", mark.name);
                    assert!(svg.contains(r#"fill="black""#), "{}", mark.name);
                    assert!(!svg.contains("<image"), "{}", mark.name);
                    let view_box = svg.split(r#"viewBox=""#).nth(1).unwrap().split('"').next().unwrap();
                    let numbers: Vec<f32> = view_box.split(' ').map(|n| n.parse().unwrap()).collect();
                    assert_eq!(numbers[2], numbers[3], "{} is not square", mark.name);
                }
                MarkColour::Own => assert!(bytes.starts_with(b"\x89PNG"), "{}", mark.name),
            }
        }
        assert_eq!(load("harness-mark/nothing.svg"), None);
    }

    #[test]
    fn a_kind_lever_runs_has_its_mark_and_a_command_has_none() {
        assert_eq!(for_kind(HarnessKind::ClaudeCode), Some(CLAUDE_CODE));
        assert_eq!(for_kind(HarnessKind::Codex), Some(CODEX));
        assert_eq!(for_kind(HarnessKind::OpenCode), Some(OPENCODE));
        assert_eq!(for_kind(HarnessKind::Antigravity), Some(ANTIGRAVITY));
        assert_eq!(for_kind(HarnessKind::Acp), None);
        assert_eq!(OPENCODE.fill(true), Some(0xf1ecec));
        assert_eq!(OPENCODE.fill(false), Some(0x211e1e));
        assert_eq!(ANTIGRAVITY.fill(true), None);
    }

    #[test]
    fn a_picture_keeps_its_colours_while_a_single_fill_mark_uses_the_theme() {
        for dark in [false, true] {
            let mut picture = ANTIGRAVITY.element(14., dark);
            assert!(picture.downcast_mut::<gpui::Img>().is_some());
            let mut vector = OPENCODE.element(14., dark);
            assert!(vector.downcast_mut::<gpui::Svg>().is_some());
        }
    }

    #[test]
    fn the_assets_list_every_mark() {
        let listed = HarnessMarkAssets.list("harness-mark/").unwrap();
        assert_eq!(listed.len(), ALL.len());
    }

    #[test]
    fn accent_monogram_and_twin_helpers_match_harness_contract() {
        assert_eq!(default_accent_for(HarnessKind::OpenCode), "#49D7E8");
        assert_eq!(default_accent_for(HarnessKind::ClaudeCode), "#D97757");
        assert_eq!(default_accent_for(HarnessKind::Acp), "#6D8191");
        assert_eq!(parse_hex_accent(" #12abCD "), Some(0x12abcd));
        assert_eq!(parse_hex_accent("12abcd"), None);
        assert_eq!(accent_color_for(HarnessKind::ClaudeCode, "invalid"), 0xd97757);
        assert_eq!(monogram(HarnessKind::OpenCode), "OC");
        assert_eq!(monogram(HarnessKind::ClaudeCode), "CC");
        assert_eq!(monogram(HarnessKind::Acp), "ACP");
        assert!(has_twin(
            "a",
            HarnessKind::OpenCode,
            [("a", HarnessKind::OpenCode), ("b", HarnessKind::OpenCode)]
        ));
        assert!(!has_twin(
            "a",
            HarnessKind::OpenCode,
            [("a", HarnessKind::OpenCode), ("b", HarnessKind::ClaudeCode)]
        ));
    }
}
