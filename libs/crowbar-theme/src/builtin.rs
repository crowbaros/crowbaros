// SPDX-License-Identifier: MIT
//! Embedded CrowbarOS themes.

use crate::{Appearance, SCHEMA_VERSION, Theme, ThemeColors};

/// Canonical ordering of built-in theme IDs.
pub const BUILTIN_THEME_IDS: [&str; 10] = [
    "nullkeel-dark",
    "nullkeel-light",
    "nullkeel-black",
    "nullkeel-paper",
    "nullkeel-mono",
    "warm-paper",
    "catppuccin-mocha",
    "tokyo-night",
    "nord",
    "gruvbox-dark",
];

/// Returns `true` if `id` is one of the embedded built-in themes.
pub fn is_builtin_id(id: &str) -> bool {
    BUILTIN_THEME_IDS.contains(&id)
}

/// Returns the canonical sort index of a built-in theme ID, if built-in.
pub(crate) fn builtin_order(id: &str) -> Option<usize> {
    BUILTIN_THEME_IDS.iter().position(|&b| b == id)
}

/// Return all embedded built-in themes in canonical display order.
pub fn builtin_themes() -> Vec<Theme> {
    vec![
        nullkeel_dark(),
        nullkeel_light(),
        nullkeel_black(),
        nullkeel_paper(),
        nullkeel_mono(),
        warm_paper(),
        catppuccin_mocha(),
        tokyo_night(),
        nord(),
        gruvbox_dark(),
    ]
}

/// Look up a single embedded built-in theme by ID.
pub fn builtin_theme(id: &str) -> Option<Theme> {
    match id {
        "nullkeel-dark" => Some(nullkeel_dark()),
        "nullkeel-light" => Some(nullkeel_light()),
        "nullkeel-black" => Some(nullkeel_black()),
        "nullkeel-paper" => Some(nullkeel_paper()),
        "nullkeel-mono" => Some(nullkeel_mono()),
        "warm-paper" => Some(warm_paper()),
        "catppuccin-mocha" => Some(catppuccin_mocha()),
        "tokyo-night" => Some(tokyo_night()),
        "nord" => Some(nord()),
        "gruvbox-dark" => Some(gruvbox_dark()),
        _ => None,
    }
}

/// Neutral palette with muted status and terminal hues used when CrowbarOS Studio Mode is enabled.
pub const fn studio_neutral_colors() -> ThemeColors {
    ThemeColors {
        details: crate::details::Details::LINKED,
        canvas: 0x111111,
        surface: 0x212121,
        surface_elevated: 0x2b2b2b,
        text: 0xe5e5e5,
        muted: 0xb8b8b8,
        line: 0x767676,
        accent: 0xe5e5e5,
        on_accent: 0x111111,
        focus: 0xe5e5e5,
        danger: 0xef9fa5,
        warning: 0xe5c07b,
        success: 0x98c379,
        ansi: [
            0x858585, 0xd46a6a, 0x7cb885, 0xd4b66a, 0x7a9ec2, 0xb084b8, 0x6fb3b8, 0xc8c8c8, 0x959595, 0xe88787,
            0x98d1a1, 0xe8cd87, 0x99bae0, 0xc9a0d1, 0x8fd1d6, 0xe5e5e5,
        ],
    }
}

pub(crate) fn high_contrast_colors(appearance: Appearance, studio: bool) -> ThemeColors {
    let dark = studio || appearance.is_dark();
    let mut palette = if dark {
        ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0,
            surface: 0x0e0e0e,
            surface_elevated: 0x191919,
            text: 0xffffff,
            muted: 0xe1e1e1,
            line: 0x858585,
            accent: 0x85f5ff,
            on_accent: 0,
            focus: 0xfff477,
            danger: 0xffa7a7,
            warning: 0xffda79,
            success: 0x87f8a8,
            ansi: [
                0x999999, 0xff9696, 0x78e998, 0xf9d475, 0x85baff, 0xe5adff, 0x6ddce6, 0xe0e0e0, 0xb0b0b0, 0xffbbbb,
                0xa8ffc1, 0xffee9b, 0xb9dbff, 0xf3ceff, 0xa5faff, 0xffffff,
            ],
        }
    } else {
        ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0xffffff,
            surface: 0xf7f7f7,
            surface_elevated: 0xf0f0f0,
            text: 0,
            muted: 0x292929,
            line: 0x6a6a6a,
            accent: 0x003545,
            on_accent: 0xffffff,
            focus: 0x00174d,
            danger: 0x730019,
            warning: 0x572b00,
            success: 0x003e1f,
            ansi: [
                0, 0x870020, 0x005530, 0x693900, 0x003a87, 0x641972, 0x00515b, 0x404040, 0x202020, 0x630018, 0x003818,
                0x4a2500, 0x002659, 0x440957, 0x003740, 0x545454,
            ],
        }
    };
    if studio {
        palette.accent = palette.text;
        palette.focus = palette.text;
    }
    palette
}

pub fn nullkeel_dark() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-dark".into(),
        name: "Nullkeel Dark".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x080d12,
            surface: 0x17212b,
            surface_elevated: 0x1f2d3a,
            text: 0xd8e5ec,
            muted: 0xa8bac7,
            line: 0x667781,
            accent: 0x49d7e8,
            on_accent: 0x080d12,
            focus: 0x79eafa,
            danger: 0xff9599,
            warning: 0xf2c97d,
            success: 0x7fd4a6,
            ansi: [
                0x718697, 0xe06c75, 0x6bc99a, 0xe8c170, 0x5fa8e8, 0xb88ce8, 0x49d7e8, 0xc4d5df, 0x94a9b7, 0xf28b92,
                0x8be0b5, 0xf5d790, 0x82c0f5, 0xd0aef5, 0x7ce6f2, 0xeaf2f7,
            ],
        },
        backgrounds: vec![
            "signal-feather.png".into(),
            "nightwatch.png".into(),
            "quiet-signal.png".into(),
        ],
        root_dir: None,
        builtin: true,
    }
}

pub fn nullkeel_light() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-light".into(),
        name: "Nullkeel Light".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Light,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0xf4f7f9,
            surface: 0xeaf0f3,
            surface_elevated: 0xffffff,
            text: 0x080d12,
            muted: 0x3e515d,
            line: 0x748695,
            accent: 0x086a78,
            on_accent: 0xffffff,
            focus: 0x003c48,
            danger: 0xa42436,
            warning: 0x754600,
            success: 0x166742,
            ansi: [
                0x080d12, 0xa42436, 0x176c45, 0x754600, 0x1d5fa3, 0x7c3fa3, 0x086a78, 0x5a6e7c, 0x3e515d, 0xc23640,
                0x1e7a52, 0x925e0b, 0x286eb3, 0x894ab1, 0x077686, 0x17212b,
            ],
        },
        backgrounds: vec![
            "hoarfrost.png".into(),
            "signal-feather.png".into(),
            "nightwatch.png".into(),
            "quiet-signal.png".into(),
        ],
        root_dir: None,
        builtin: true,
    }
}

pub fn nullkeel_black() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-black".into(),
        name: "Nullkeel Black".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x000000,
            surface: 0x0a1117,
            surface_elevated: 0x111c25,
            text: 0xe9f5fa,
            muted: 0xb2c7d3,
            line: 0x566b7e,
            accent: 0x49d7e8,
            on_accent: 0x000000,
            focus: 0x78e7f2,
            danger: 0xff929a,
            warning: 0xffce82,
            success: 0x85e7bd,
            ansi: [
                0x6a8294, 0xf17b85, 0x79d8ad, 0xf4c276, 0x72b8f7, 0xca98f3, 0x49d7e8, 0xd8e5ec, 0x97afbf, 0xff9ba1,
                0xa2f6c8, 0xffe1a0, 0x9ad2ff, 0xe1c2ff, 0x8bf5ff, 0xffffff,
            ],
        },
        backgrounds: vec!["black.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn nullkeel_paper() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-paper".into(),
        name: "Nullkeel Paper".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::WarmPaper,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0xf6f3eb,
            surface: 0xe9e6db,
            surface_elevated: 0xfffdf6,
            text: 0x172322,
            muted: 0x465957,
            line: 0x78837b,
            accent: 0x166c67,
            on_accent: 0xfffdf6,
            focus: 0x173b39,
            danger: 0x982f32,
            warning: 0x6c450a,
            success: 0x345f34,
            ansi: [
                0x172322, 0x982f32, 0x376437, 0x6c450a, 0x264f78, 0x753c64, 0x14645f, 0x575e56, 0x465957, 0xb53539,
                0x41734c, 0x916019, 0x356693, 0x914b7c, 0x14716d, 0x2f3832,
            ],
        },
        backgrounds: vec!["rag-paper.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn nullkeel_mono() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-mono".into(),
        name: "Nullkeel Mono".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x080808,
            surface: 0x181818,
            surface_elevated: 0x202020,
            text: 0xf5f5f5,
            muted: 0xbcbcbc,
            line: 0x707070,
            accent: 0xf5f5f5,
            on_accent: 0x080808,
            focus: 0xffffff,
            danger: 0xeaeaea,
            warning: 0xd8d8d8,
            success: 0xb8b8b8,
            ansi: [
                0x828282, 0xc8c8c8, 0xb8b8b8, 0xd8d8d8, 0xa0a0a0, 0xb0b0b0, 0xe8e8e8, 0xf0f0f0, 0x909090, 0xd0d0d0,
                0xc0c0c0, 0xe0e0e0, 0xa8a8a8, 0xb4b4b4, 0xececec, 0xffffff,
            ],
        },
        backgrounds: vec!["silverpoint.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn warm_paper() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "warm-paper".into(),
        name: "Warm Paper".into(),
        author: "CrowbarOS".into(),
        credits: None,
        appearance: Appearance::WarmPaper,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0xf7f2e8,
            surface: 0xeae3d7,
            surface_elevated: 0xfcf9f2,
            text: 0x211f1c,
            muted: 0x585246,
            line: 0x8c8071,
            accent: 0x476765,
            on_accent: 0xfcf9f2,
            focus: 0x243934,
            danger: 0x9b2d29,
            warning: 0x724204,
            success: 0x285f3d,
            ansi: [
                0x211f1c, 0x9b2d29, 0x2f7048, 0x724204, 0x2d5b85, 0x7c4678, 0x2b6e75, 0x6b6458, 0x585246, 0xb53932,
                0x31784d, 0x905a11, 0x3d72a3, 0x965891, 0x31777d, 0x312d27,
            ],
        },
        backgrounds: vec![
            "signal-feather.png".into(),
            "nightwatch.png".into(),
            "quiet-signal.png".into(),
        ],
        root_dir: None,
        builtin: true,
    }
}

pub fn catppuccin_mocha() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "catppuccin-mocha".into(),
        name: "Catppuccin Mocha".into(),
        author: "Catppuccin Org".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x1e1e2e,
            surface: 0x11111b,
            surface_elevated: 0x181825,
            text: 0xcdd6f4,
            muted: 0xbac2de,
            line: 0x6c7086,
            accent: 0x89b4fa,
            on_accent: 0x11111b,
            focus: 0xf5e0dc,
            danger: 0xf38ba8,
            warning: 0xf9e2af,
            success: 0xa6e3a1,
            ansi: [
                0x9399b2, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8, 0x9da3bd, 0xf37799,
                0x89d88b, 0xebd391, 0x74a8fc, 0xf2aede, 0x6bd7ca, 0xbac2de,
            ],
        },
        backgrounds: vec!["signal-feather.png".into(), "nightwatch.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn tokyo_night() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "tokyo-night".into(),
        name: "Tokyo Night".into(),
        author: "Enkia and CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x1a1b26,
            surface: 0x1e202e,
            surface_elevated: 0x202330,
            text: 0xc0caf5,
            muted: 0xa9b1d6,
            line: 0x646e9c,
            accent: 0x7aa2f7,
            on_accent: 0x16161e,
            focus: 0xb4f9f8,
            danger: 0xf88b9f,
            warning: 0xff9e64,
            success: 0x9ece6a,
            ansi: [
                0x9699a8, 0xf7768e, 0x73daca, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6, 0x9699a8, 0xf7768e,
                0x73daca, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xacb0d0,
            ],
        },
        backgrounds: vec!["signal-feather.png".into(), "nightwatch.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn nord() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nord".into(),
        name: "Nord".into(),
        author: "Sven Greb".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x2e3440,
            surface: 0x353b49,
            surface_elevated: 0x3b4252,
            text: 0xeceff4,
            muted: 0xd8dee9,
            line: 0x878f9f,
            accent: 0xc2dfe7,
            on_accent: 0x2e3440,
            focus: 0xf9fafc,
            danger: 0xeed6d8,
            warning: 0xf0d9a9,
            success: 0xceddc2,
            ansi: [
                0x99a0ad, 0xc9919a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb794b2, 0x88c0d0, 0xe5e9f0, 0xaab1bf, 0xc9919a,
                0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb794b2, 0x8fbcbb, 0xeceff4,
            ],
        },
        backgrounds: vec!["signal-feather.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}

pub fn gruvbox_dark() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "gruvbox-dark".into(),
        name: "Gruvbox Dark".into(),
        author: "Pavel Pertsev and CrowbarOS".into(),
        credits: None,
        appearance: Appearance::Dark,
        colors: ThemeColors {
            details: crate::details::Details::LINKED,
            canvas: 0x282828,
            surface: 0x32302f,
            surface_elevated: 0x3c3836,
            text: 0xebdbb2,
            muted: 0xd5c4a1,
            line: 0x928374,
            accent: 0xfabd2f,
            on_accent: 0x282828,
            focus: 0xe6edea,
            danger: 0xfdb6ae,
            warning: 0xffc08c,
            success: 0xcdcf67,
            ansi: [
                0xa89984, 0xe38783, 0xa2a131, 0xd79921, 0x74a4a6, 0xc589a4, 0x77a779, 0xd5c4a1, 0xbdae93, 0xfc6d5d,
                0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        },
        backgrounds: vec!["nightwatch.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}
