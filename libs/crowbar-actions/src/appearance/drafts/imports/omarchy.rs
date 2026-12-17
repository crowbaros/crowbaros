// SPDX-License-Identifier: MIT

use super::{ActionError, MAX_FIELDS, MAX_KEY, MAX_PALETTE, Palette, backgrounds, invalid, local};
use crowbar_theme::{
    Appearance, ThemeColors, color::Rgb, contrast_ratio, extract, mix, parse_hex, relative_luminance,
    validation::public_label_issue,
};
use std::path::Path;

const FILE: &str = "colors.toml";
const ANSI: [&str; 16] = [
    "background",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "foreground",
    "muted",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_foreground",
];

fn malformed() -> ActionError {
    ActionError::invalid_input("Choose a flat Omarchy colors.toml with simple fields and six-digit hex colors.")
}

fn parse(bytes: &[u8]) -> Result<toml::Table, ActionError> {
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    if text.trim_start().starts_with("#!") || text.contains('\0') {
        return Err(malformed());
    }
    let mut count = 0;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let (key, value) = line.split_once('=').ok_or_else(malformed)?;
        let key = key.trim_end();
        count += 1;
        if count > MAX_FIELDS
            || key.len() > MAX_KEY
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || value.trim_start().starts_with(['[', '{'])
        {
            return Err(malformed());
        }
    }
    let table: toml::Table = toml::from_str(text).map_err(|_| malformed())?;
    if table.len() != count || table.values().any(|v| v.is_array() || v.is_table()) {
        return Err(malformed());
    }
    Ok(table)
}

fn label(table: &mut toml::Table, key: &str) -> Result<Option<String>, ActionError> {
    table
        .remove(key)
        .map(|value| {
            let text = value.as_str().ok_or_else(malformed)?;
            if public_label_issue(text).is_some() {
                return Err(ActionError::invalid_input(
                    "Use palette names and credits without paths, addresses or control characters.",
                ));
            }
            Ok(text.trim().to_owned())
        })
        .transpose()
}

fn color(table: &mut toml::Table, key: &str) -> Result<Option<u32>, ActionError> {
    table
        .remove(key)
        .map(|value| {
            let text = value.as_str().ok_or_else(malformed)?;
            let invalid = || ActionError::invalid_input(format!("Use a six-digit hex color for {key}."));
            if public_label_issue(text).is_some() {
                return Err(invalid());
            }
            parse_hex(text).map_err(|_| invalid())
        })
        .transpose()
}

fn alias(table: &mut toml::Table, key: &str, fallback: &str) {
    if !table.contains_key(key)
        && let Some(value) = table.remove(fallback)
    {
        table.insert(key.into(), value);
    }
}

fn terminal(table: &mut toml::Table) -> Result<[Option<u32>; 16], ActionError> {
    for (key, other) in [
        ("background", "bg"),
        ("foreground", "fg"),
        ("dark_foreground", "dark_fg"),
        ("lighter_background", "lighter_bg"),
        ("bright_foreground", "bright_fg"),
        ("magenta", "purple"),
        ("bright_magenta", "bright_purple"),
        ("selection", "selection_background"),
    ] {
        alias(table, key, other);
    }
    let mut ansi = [None; 16];
    for (i, key) in ANSI.iter().enumerate() {
        ansi[i] = match color(table, key)? {
            Some(value) => Some(value),
            None => color(table, &format!("color{i}"))?,
        };
    }
    Ok(ansi)
}

fn convert(table: &mut toml::Table, inferred: &mut Vec<String>) -> Result<(Appearance, ThemeColors), ActionError> {
    let ansi = terminal(table)?;
    let canvas = ansi[0].ok_or_else(malformed)?;
    let text = ansi[7].ok_or_else(malformed)?;
    let tone = match label(table, "mode")?.as_deref() {
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        None => {
            inferred.push("Tone".to_owned());
            if relative_luminance(canvas) < relative_luminance(text) {
                Appearance::Dark
            } else {
                Appearance::Light
            }
        }
        _ => return Err(malformed()),
    };
    let accent = if let Some(value) = color(table, "accent")? {
        value
    } else {
        inferred.push("Accent".into());
        ansi[4].ok_or_else(malformed)?
    };
    let mut colors = extract::palette_from_accent(accent, tone);
    colors.canvas = canvas;
    colors.text = text;
    colors.accent = accent;
    colors.on_accent = if contrast_ratio(accent, 0) > contrast_ratio(accent, 0xffffff) {
        0
    } else {
        0xffffff
    };
    colors.focus = accent;
    colors.surface = color(table, "lighter_background")?.unwrap_or_else(|| {
        inferred.push("Surface".into());
        mix(canvas, text, 0.06)
    });
    colors.surface_elevated = mix(colors.surface, text, 0.06);
    colors.muted = color(table, "dark_foreground")?.unwrap_or_else(|| {
        inferred.push("Muted".into());
        mix(canvas, text, 0.68)
    });
    colors.line = ansi[8].unwrap_or_else(|| mix(canvas, text, 0.4));
    colors.details.selection = color(table, "selection")?.map(Rgb::from_color);
    for (i, entry) in ansi.into_iter().enumerate() {
        if let Some(value) = entry {
            colors.ansi[i] = value;
        } else {
            inferred.push(format!("ANSI {i}"));
            colors.ansi[i] = match i {
                8 => colors.muted,
                9..=14 => mix(colors.ansi[i - 8], 0xffffff, 0.2),
                15 => text,
                _ => colors.ansi[i],
            }
        }
    }
    colors.danger = colors.ansi[1];
    colors.success = colors.ansi[2];
    colors.warning = colors.ansi[3];
    inferred
        .push("Elevated, On accent, Focus, Line, Danger, Warning, Success, Hover, Pressed and syntax colors".into());
    if colors.details.selection.is_none() {
        inferred.push("Selection".into());
    }
    Ok((tone, colors))
}

pub(super) fn read(path: &Path) -> Result<Palette, ActionError> {
    let path = local(path)?;
    let root = if path.is_dir() {
        path
    } else if path.ends_with(FILE) {
        path.parent().ok_or_else(invalid)?
    } else {
        return Err(malformed());
    };
    let (_, bytes) = super::read(root, Path::new(FILE), MAX_PALETTE).map_err(|_| {
        ActionError::invalid_input(
            "Choose a folder with a readable colors.toml up to 256 KiB, without links or executable permissions.",
        )
    })?;
    let mut table = parse(&bytes)?;
    let name = label(&mut table, "name")?.unwrap_or_else(|| {
        root.file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.starts_with('.') && public_label_issue(s).is_none())
            .unwrap_or("Imported colors")
            .into()
    });
    let mut credit = vec!["Omarchy".to_owned()];
    for key in ["author", "credits", "license"] {
        if let Some(value) = label(&mut table, key)? {
            credit.push(value);
        }
    }
    if credit.len() == 1 {
        credit.push("No credit supplied".into());
    }
    let mut inferred = Vec::new();
    let (tone, colors) = convert(&mut table, &mut inferred)?;
    let mut skipped = table.keys().cloned().collect::<Vec<_>>();
    skipped.sort();
    let mut palette = Palette {
        source: format!("Omarchy · {name} · {FILE}"),
        name,
        credits: credit.join(" · "),
        tone,
        colors,
        inferred,
        skipped,
        pictures: Vec::new(),
    };
    palette.skipped.push("All scripts and app settings".into());
    backgrounds(root, &mut palette)?;
    Ok(palette)
}
