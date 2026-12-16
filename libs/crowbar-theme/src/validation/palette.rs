// SPDX-License-Identifier: MIT

use super::{ContrastWarning, Result, json::Field};
use crate::{ThemeColors, color::selection_background, contrast_ratio, parse_hex};
use serde::Deserialize;

pub(super) const ROLES: &[&str] = &[
    "canvas",
    "surface",
    "surface_elevated",
    "text",
    "muted",
    "line",
    "accent",
    "on_accent",
    "focus",
    "danger",
    "warning",
    "success",
    "ansi",
];

pub(super) fn fields(colors: &Field<'_>, legacy: bool) -> Result<()> {
    colors.only(ROLES)?;
    for role in ROLES {
        let Some(field) = colors.get(role) else { continue };
        if *role == "ansi" {
            let entries = field.array()?;
            if entries.len() != 16 {
                return Err(field.invalid("expected exactly 16 ANSI colors"));
            }
            for (index, value) in entries.iter().enumerate() {
                color(&Field::new(&format!("{}[{index}]", field.path), value), legacy)?;
            }
        } else {
            color(&field, legacy)?;
        }
    }
    Ok(())
}

pub(super) fn check(colors: &Field<'_>, legacy: bool, warnings: &mut Vec<ContrastWarning>) -> Result<ThemeColors> {
    fields(colors, legacy)?;
    for role in ROLES {
        colors.require(role)?;
    }
    let palette = ThemeColors::deserialize(colors.value).map_err(|e| colors.invalid(e))?;
    let mut pair = |role: &str, fg, background: &str, bg, minimum| {
        let ratio = contrast_ratio(fg, bg);
        if ratio < minimum {
            warnings.push(ContrastWarning {
                path: colors.child(role),
                against: background.to_owned(),
                ratio,
                minimum,
            });
        }
    };
    for (surface, bg) in [
        ("canvas", palette.canvas),
        ("surface", palette.surface),
        ("surface_elevated", palette.surface_elevated),
    ] {
        let selected = selection_background(bg, palette.focus);
        let surface = colors.child(surface);
        let selection = format!("{surface} (selection)");
        for (role, fg) in [
            ("text", palette.text),
            ("muted", palette.muted),
            ("danger", palette.danger),
            ("warning", palette.warning),
            ("success", palette.success),
        ] {
            pair(role, fg, &surface, bg, 4.5);
            pair(role, fg, &selection, selected, 4.5);
        }
        pair("accent", palette.accent, &surface, bg, 4.5);
        pair("focus", palette.focus, &surface, bg, 3.0);
        pair("focus", palette.focus, &selection, selected, 3.0);
        pair("line", palette.line, &surface, bg, 3.0);
    }
    pair(
        "on_accent",
        palette.on_accent,
        &colors.child("accent"),
        palette.accent,
        4.5,
    );
    Ok(palette)
}

fn color(field: &Field<'_>, legacy: bool) -> Result<()> {
    let value = field.text()?;
    if (!legacy && (!value.starts_with('#') || value.len() != 7)) || parse_hex(value).is_err() {
        return Err(field.invalid("expected an opaque sRGB color such as #101820"));
    }
    Ok(())
}
