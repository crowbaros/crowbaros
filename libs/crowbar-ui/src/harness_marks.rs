// SPDX-License-Identifier: MIT
//! The marks of the harnesses, for every app that shows one: each one's
//! asset and the colour it is drawn in.
//!
//! A mark is an SVG of one fill, which an app draws in the mark's own colour
//! with `gpui::svg()`; a lighter part is that fill at a quarter of its
//! strength. Antigravity's mark is a picture in its own colours, drawn with
//! `gpui::img()`. An app serves the marks by adding [`HarnessMarkAssets`] to
//! its assets, or by asking [`load`] for a path its own assets do not have.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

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

/// The mark of a kind of harness, by the name Lever gives the kind
/// (`HarnessKind::as_str`). An Agent Client Protocol command can be any
/// program, so it has none.
pub fn for_kind(kind: &str) -> Option<HarnessMarkArt> {
    match kind {
        "claude-code" => Some(CLAUDE_CODE),
        "opencode" => Some(OPENCODE),
        _ => None,
    }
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
                    // One fill, which the app sets, and a square to draw it in.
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
        assert_eq!(for_kind("claude-code"), Some(CLAUDE_CODE));
        assert_eq!(for_kind("opencode"), Some(OPENCODE));
        assert_eq!(for_kind("acp"), None);
        assert_eq!(OPENCODE.fill(true), Some(0xf1ecec));
        assert_eq!(OPENCODE.fill(false), Some(0x211e1e));
        assert_eq!(ANTIGRAVITY.fill(true), None);
    }

    #[test]
    fn the_assets_list_every_mark() {
        let listed = HarnessMarkAssets.list("harness-mark/").unwrap();
        assert_eq!(listed.len(), ALL.len());
    }
}
