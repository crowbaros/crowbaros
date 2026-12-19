// SPDX-License-Identifier: MIT

mod github;
pub use github::import_omarchy;

use super::{ActionError, MAX_FIELDS, MAX_KEY, MAX_PALETTE, Mapping, Palette, backgrounds, invalid, local};
use crowbar_theme::{
    Appearance, ThemeColors, color::Rgb, contrast_ratio, extract, mix, relative_luminance,
    validation::public_label_issue,
};
use std::path::Path;

pub(super) const FILE: &str = "colors.toml";
const MARKER: &str = "light.mode";
const LICENSE: &str = "LICENSE";
const MAX_LICENSE: u64 = 64 * 1024;
const MAX_MARKER: u64 = 4096;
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
        .map(|value| super::label(value.as_str().ok_or_else(malformed)?))
        .transpose()
}

fn color(table: &mut toml::Table, key: &str) -> Result<Option<u32>, ActionError> {
    let value = peek(table, key)?;
    table.remove(key);
    Ok(value)
}

fn peek(table: &toml::Table, key: &str) -> Result<Option<u32>, ActionError> {
    table
        .get(key)
        .map(|value| super::rgb(key, value.as_str().ok_or_else(malformed)?))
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

fn elevated(canvas: u32, surface: u32, text: u32) -> u32 {
    let base = relative_luminance(canvas);
    let panel = relative_luminance(surface);
    let next = mix(surface, text, 0.06);
    if panel > base && relative_luminance(next) <= panel {
        mix(surface, 0xffffff, 0.5)
    } else if panel < base && relative_luminance(next) >= panel {
        mix(surface, 0, 0.5)
    } else {
        next
    }
}

#[test]
fn elevation_never_reverses_a_gray_ramp_even_when_the_text_is_on_the_other_side() {
    for canvas in 0..=255 {
        for surface in 0..=255 {
            for text in [0, 0xffffff] {
                let raised = elevated(canvas * 0x010101, surface * 0x010101, text);
                if canvas < surface {
                    assert!(raised >= surface * 0x010101);
                } else if canvas > surface {
                    assert!(raised <= surface * 0x010101);
                }
            }
        }
    }
}

fn convert(
    table: &mut toml::Table,
    marker: bool,
    inferred: &mut Vec<String>,
    mapped: &mut Vec<&'static str>,
) -> Result<(Appearance, ThemeColors), ActionError> {
    let ansi = terminal(table)?;
    let canvas = ansi[0].ok_or_else(malformed)?;
    let text = ansi[7].ok_or_else(malformed)?;
    let tone = match label(table, "mode")?.as_deref() {
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        None if marker => {
            inferred.push("Light from light.mode".into());
            Appearance::Light
        }
        None => super::tone(canvas, text, inferred),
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
    colors.on_accent = super::on_accent(accent);
    colors.focus = accent;
    let lighter = color(table, "lighter_background")?;
    let dark = peek(table, "dark_background")?;
    let darker = peek(table, "darker_background")?;
    colors.surface = if let Some(value) = lighter {
        mapped.push("lighter_background → Surface");
        value
    } else if !tone.is_dark()
        && let Some(value) = dark
    {
        table.remove("dark_background");
        mapped.push("dark_background → Surface");
        value
    } else {
        inferred.push("Surface".into());
        mix(canvas, text, 0.06)
    };
    let lower = |v: &u32| {
        !tone.is_dark()
            && relative_luminance(colors.surface) <= relative_luminance(canvas)
            && relative_luminance(*v) < relative_luminance(colors.surface)
    };
    colors.surface_elevated = if let Some(value) = dark.filter(lower) {
        table.remove("dark_background");
        mapped.push("dark_background → Elevated");
        value
    } else if let Some(value) = darker.filter(lower) {
        table.remove("darker_background");
        mapped.push("darker_background → Elevated");
        value
    } else {
        inferred.push("Elevated".into());
        elevated(canvas, colors.surface, text)
    };
    colors.muted = color(table, "dark_foreground")?.unwrap_or_else(|| {
        inferred.push("Muted".into());
        mix(canvas, text, 0.68)
    });
    colors.line = ansi[8].unwrap_or_else(|| mix(canvas, text, 0.4));
    colors.details.selection = color(table, "selection")?.map(Rgb::from_color);
    inferred.push("Comment from Muted".into());
    if let Some(value) = color(table, "orange")? {
        colors.details.number = Some(Rgb::from_color(value));
        mapped.push("orange → Number");
    } else {
        inferred.push("Number".into());
    }
    if let Some(value) = peek(table, "brown")?
        && [canvas, colors.surface]
            .into_iter()
            .all(|bg| contrast_ratio(value, bg) >= 4.5)
    {
        table.remove("brown");
        colors.details.punctuation = Some(Rgb::from_color(value));
        mapped.push("brown → Punctuation");
    } else {
        inferred.push("Punctuation".into());
    }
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
    inferred.push("On accent, Focus, Line, Danger, Warning, Success, Hover, Pressed, Keyword and String".into());
    if colors.details.selection.is_none() {
        inferred.push("Selection".into());
    }
    Ok((tone, colors))
}

fn display_name(slug: Option<&str>) -> String {
    let Some(slug) = slug.filter(|s| !s.starts_with('.') && public_label_issue(s).is_none()) else {
        return "Imported colors".into();
    };
    let Some(name) = slug.strip_prefix("omarchy-").and_then(|s| s.strip_suffix("-theme")) else {
        return slug.trim().to_owned();
    };
    let title = name
        .split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut word = word.to_owned();
            if let Some(first) = word.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            word
        })
        .collect::<Vec<_>>()
        .join(" ");
    if title.trim().is_empty() {
        "Imported colors".into()
    } else {
        title
    }
}

fn plain_notice(bytes: &[u8]) -> Result<&str, ActionError> {
    let invalid = || ActionError::invalid_input("Choose a plain UTF-8 LICENSE notice.");
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with("#!") || text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(invalid());
    }
    Ok(text)
}

fn credits(table: &mut toml::Table, owner: Option<&str>, notice: Option<&[u8]>) -> Result<String, ActionError> {
    let mut parts = vec!["Omarchy".to_owned()];
    let author = label(table, "author")?;
    let license = label(table, "license")?;
    parts.extend(author.clone());
    parts.extend(label(table, "credits")?);
    parts.extend(license.clone());
    let mut credit = parts.join(" · ");
    let mut add = |s: &str| {
        let candidate = format!("{credit} · {}", s.trim());
        if public_label_issue(s).is_none() && public_label_issue(&candidate).is_none() {
            credit = candidate;
        }
    };
    if let Some(owner) = owner.filter(|_| author.is_none()) {
        add(&format!("GitHub {owner}"));
    }
    if let Some(bytes) = notice {
        let text = plain_notice(bytes)?;
        let copyright = |s: &str| s.trim_start().starts_with("Copyright") || s.trim_start().starts_with('©');
        if license.is_none()
            && let Some(title) = text.lines().find(|s| !s.trim().is_empty())
            && !copyright(title)
            && (title.to_ascii_lowercase().contains("license") || title.trim() == "MIT")
        {
            add(title);
        }
        if let Some(line) = text.lines().find(|line| copyright(line)) {
            add(line);
        }
        if credit == "Omarchy" {
            credit.push_str(" · See LICENSE");
        }
    }
    if credit == "Omarchy" {
        credit.push_str(" · No credit supplied");
    }
    Ok(credit)
}

fn palette(
    bytes: &[u8],
    slug: Option<&str>,
    owner: Option<&str>,
    marker: bool,
    notice: Option<&[u8]>,
    executable: impl IntoIterator<Item = &'static str>,
) -> Result<Palette, ActionError> {
    let mut table = parse(bytes)?;
    let name = label(&mut table, "name")?.unwrap_or_else(|| display_name(slug));
    let credits = credits(&mut table, owner, notice)?;
    let mut inferred = Vec::new();
    let mut mapped = Vec::new();
    let (tone, colors) = convert(&mut table, marker, &mut inferred, &mut mapped)?;
    let mut skipped = table.keys().cloned().collect::<Vec<_>>();
    skipped.sort();
    skipped.push("All scripts and app settings".into());
    for file in executable {
        skipped.push(format!("Ignored executable bits on {file}"));
    }
    Ok(Palette {
        source: format!("Omarchy · {name} · {FILE}"),
        mapping: (!mapped.is_empty()).then(|| Mapping {
            desktop: mapped.join(" · "),
            terminal: "Named ANSI colors take priority over color0 through color15.".into(),
        }),
        name,
        credits,
        tone,
        colors,
        inferred,
        skipped,
        pictures: Vec::new(),
    })
}

pub(super) fn read(path: &Path) -> Result<super::Draft, ActionError> {
    let path = local(path)?;
    let root = if path.is_dir() {
        path
    } else if path.ends_with(FILE) {
        path.parent().ok_or_else(invalid)?
    } else {
        return Err(malformed());
    };
    let mut executable = Vec::new();
    let mut load = |name: &'static str, limit| {
        let data = super::read(root, Path::new(name), limit)?;
        if data.executable {
            executable.push(name);
        }
        Ok::<_, crowbar_fs::ReadError>(data.bytes)
    };
    let bytes = load(FILE, MAX_PALETTE).map_err(|_| {
        ActionError::invalid_input("Choose a folder with a readable colors.toml up to 256 KiB, without links.")
    })?;
    let mut optional = |name, limit| match load(name, limit) {
        Ok(data) => Ok(Some(data)),
        Err(crowbar_fs::ReadError::NotFound(_)) => Ok(None),
        Err(_) => Err(invalid()),
    };
    let mut palette = palette(
        &bytes,
        root.file_name().and_then(|s| s.to_str()),
        None,
        optional(MARKER, MAX_MARKER)?.is_some(),
        optional(LICENSE, MAX_LICENSE)?.as_deref(),
        executable,
    )?;
    let folder = root.join("backgrounds");
    backgrounds(&mut palette, &folder, super::entries(&folder)?, |name, limit| {
        super::read(root, &Path::new("backgrounds").join(name), limit).map_err(|_| invalid())
    })?;
    super::draft(palette)
}
