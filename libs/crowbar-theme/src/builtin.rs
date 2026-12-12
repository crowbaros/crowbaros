// SPDX-License-Identifier: MIT
//! Embedded built-in CrowbarOS themes, mirrored in `themes/<id>/theme.json`.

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
        canvas: 0x111111,
        surface: 0x212121,
        surface_elevated: 0x2b2b2b,
        text: 0xe5e5e5,
        muted: 0xb8b8b8,
        line: 0x767676,
        accent: 0xe5e5e5,
        on_accent: 0x111111,
        focus: 0xe5e5e5,
        danger: 0xeb858d,
        warning: 0xe5c07b,
        success: 0x98c379,
        ansi: [
            0x858585, 0xd46a6a, 0x7cb885, 0xd4b66a, 0x7a9ec2, 0xb084b8, 0x6fb3b8, 0xc8c8c8, 0x959595, 0xe88787,
            0x98d1a1, 0xe8cd87, 0x99bae0, 0xc9a0d1, 0x8fd1d6, 0xe5e5e5,
        ],
    }
}

pub fn nullkeel_dark() -> Theme {
    Theme {
        schema_version: SCHEMA_VERSION,
        id: "nullkeel-dark".into(),
        name: "Nullkeel Dark".into(),
        author: "CrowbarOS".into(),
        appearance: Appearance::Dark,
        colors: ThemeColors {
            canvas: 0x080d12,
            surface: 0x17212b,
            surface_elevated: 0x1f2d3a,
            text: 0xd8e5ec,
            muted: 0xa8bac7,
            line: 0x667781,
            accent: 0x49d7e8,
            on_accent: 0x080d12,
            focus: 0x79eafa,
            danger: 0xff8f94,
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
        appearance: Appearance::Light,
        colors: ThemeColors {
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
            success: 0x176c45,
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
        appearance: Appearance::Dark,
        colors: ThemeColors {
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
        appearance: Appearance::WarmPaper,
        colors: ThemeColors {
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
            success: 0x376437,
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
        appearance: Appearance::Dark,
        colors: ThemeColors {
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
        appearance: Appearance::WarmPaper,
        colors: ThemeColors {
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
            success: 0x2f7048,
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
        author: "Catppuccin".into(),
        appearance: Appearance::Dark,
        colors: ThemeColors {
            canvas: 0x1e1e2e,
            surface: 0x313244,
            surface_elevated: 0x45475a,
            text: 0xcdd6f4,
            muted: 0xa6adc8,
            line: 0x585b70,
            accent: 0x89b4fa,
            on_accent: 0x11111b,
            focus: 0xb4befe,
            danger: 0xf38ba8,
            warning: 0xf9e2af,
            success: 0xa6e3a1,
            ansi: [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, 0x585b70, 0xf38ba8,
                0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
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
        author: "Tokyo Night".into(),
        appearance: Appearance::Dark,
        colors: ThemeColors {
            canvas: 0x1a1b26,
            surface: 0x24283b,
            surface_elevated: 0x2f3549,
            text: 0xc0caf5,
            muted: 0x9aa5ce,
            line: 0x414868,
            accent: 0x7aa2f7,
            on_accent: 0x15161e,
            focus: 0x7dcfff,
            danger: 0xf7768e,
            warning: 0xe0af68,
            success: 0x9ece6a,
            ansi: [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6, 0x414868, 0xf7768e,
                0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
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
        author: "Arctic Ice Studio".into(),
        appearance: Appearance::Dark,
        colors: ThemeColors {
            canvas: 0x2e3440,
            surface: 0x3b4252,
            surface_elevated: 0x434c5e,
            text: 0xeceff4,
            muted: 0xd8dee9,
            line: 0x4c566a,
            accent: 0x88c0d0,
            on_accent: 0x2e3440,
            focus: 0x81a1c1,
            danger: 0xbf616a,
            warning: 0xebcb8b,
            success: 0xa3be8c,
            ansi: [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a,
                0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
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
        author: "Gruvbox".into(),
        appearance: Appearance::Dark,
        colors: ThemeColors {
            canvas: 0x282828,
            surface: 0x3c3836,
            surface_elevated: 0x504945,
            text: 0xebdbb2,
            muted: 0xbdae93,
            line: 0x665c54,
            accent: 0xfabd2f,
            on_accent: 0x282828,
            focus: 0xfe8019,
            danger: 0xfb4934,
            warning: 0xfabd2f,
            success: 0xb8bb26,
            ansi: [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934,
                0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        },
        backgrounds: vec!["nightwatch.png".into(), "quiet-signal.png".into()],
        root_dir: None,
        builtin: true,
    }
}
