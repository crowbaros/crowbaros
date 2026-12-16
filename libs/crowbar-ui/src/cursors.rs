// SPDX-License-Identifier: MIT

use crowbar_theme::cursor::Family;
use gpui::{Image, ImageFormat};
use std::sync::Arc;

macro_rules! catalog {
    ($($variant:ident => ($name:literal, $x:literal, $y:literal),)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum CursorShape {
            $($variant,)+
        }

        impl CursorShape {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            pub const fn hotspot(self) -> [u8;2] {
                match self {
                    $(Self::$variant => [$x,$y],)+
                }
            }

            fn source(self) -> &'static str {
                match self {
                    $(Self::$variant => include_str!(concat!("../assets/cursors/",$name,".svg")),)+
                }
            }
        }
    };
}

catalog! {
    Arrow => ("arrow", 3, 2),
    ContextMenu => ("context-menu", 2, 2),
    Help => ("help", 2, 2),
    Pointer => ("pointer", 8, 2),
    Progress => ("progress", 2, 2),
    Wait => ("wait", 12, 12),
    Cell => ("cell", 12, 12),
    Crosshair => ("crosshair", 12, 12),
    Text => ("text", 12, 12),
    VerticalText => ("vertical-text", 12, 12),
    Alias => ("alias", 2, 2),
    Copy => ("copy", 2, 2),
    Move => ("move", 12, 12),
    NoDrop => ("no-drop", 2, 2),
    NotAllowed => ("not-allowed", 12, 12),
    Grab => ("grab", 12, 12),
    Grabbing => ("grabbing", 12, 12),
    East => ("east", 12, 12),
    North => ("north", 12, 12),
    NorthEast => ("north-east", 12, 12),
    NorthWest => ("north-west", 12, 12),
    South => ("south", 12, 12),
    SouthEast => ("south-east", 12, 12),
    SouthWest => ("south-west", 12, 12),
    West => ("west", 12, 12),
    Horizontal => ("horizontal", 12, 12),
    Vertical => ("vertical", 12, 12),
    DiagonalUp => ("diagonal-up", 12, 12),
    DiagonalDown => ("diagonal-down", 12, 12),
    Column => ("column", 12, 12),
    Row => ("row", 12, 12),
    ZoomIn => ("zoom-in", 9, 9),
    ZoomOut => ("zoom-out", 9, 9),
}

impl CursorShape {
    /// The contour, body and lower facet in sRGB.
    pub const fn inks(family: Family) -> [u32; 3] {
        match family {
            Family::Outline => [0x10151a, 0xffffff, 0xffffff],
            Family::Solid => [0xffffff, 0x10151a, 0x10151a],
            Family::Duotone => [0x10151a, 0xffffff, 0x949ca4],
        }
    }

    pub fn paint(self, [edge, body, facet]: [u32; 3]) -> String {
        self.source()
            .replace("#111\"", &format!("#{edge:06x}\""))
            .replace("#fff\"", &format!("#{body:06x}\""))
            .replace("#aaa\"", &format!("#{facet:06x}\""))
    }

    pub fn image(self, family: Family) -> Arc<Image> {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            self.paint(Self::inks(family)).into_bytes(),
        ))
    }
}
