// SPDX-License-Identifier: MIT

mod github;
pub(super) use github::{import, import_entry};

use super::{
    ActionError, MAX_FIELDS, MAX_KEY, MAX_PALETTE, Mapping, Palette, backgrounds, check_name, invalid, is_public_label,
    local,
    marketplace::{Entry, MAX_NAME},
    public_credits_issue, unseen,
};
use crate::{appearance::library::source::NO_LICENSE, text::plain_line};
use crowbar_theme::{
    Appearance, MAX_CREDITS, ThemeColors, color::Rgb, contrast_ratio, extract, mix, relative_luminance,
};
use std::path::Path;

pub(super) const FILE: &str = "colors.toml";
const PAGES: &str = "themes.omarchy.org";
const MARKER: &str = "light.mode";
const LICENSE: &str = "LICENSE";
const LICENSES: [&str; 4] = ["license", "licence", "copying", "unlicense"];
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

/// All that a `colors.toml` says, whether or not it has the colors of a theme.
fn loose_table(bytes: &[u8]) -> toml::Table {
    let text = std::str::from_utf8(bytes).unwrap_or_default();
    toml::from_str(text).unwrap_or_default()
}

/// Where a theme that was not on this machine came from.
struct Origin<'a> {
    project: &'a str,
    commit: &'a str,
    listed: Option<&'a Entry>,
    /// What the repository's `colors.toml` says, even if its colors cannot be used.
    own: toml::Table,
    notice: Option<Notice>,
}

/// A repository's license file, whose text is missing if it cannot be read.
struct Notice {
    file: String,
    text: Option<String>,
}

fn is_license(file: &str) -> bool {
    let file = file.to_ascii_lowercase();
    let stem = [".md", ".txt", ".rst"].iter().find_map(|end| file.strip_suffix(end));
    LICENSES.contains(&stem.unwrap_or(&file))
}

/// A license from the network as plain lines, in whatever encoding and markup it came.
fn loose_text(bytes: &[u8]) -> String {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    };
    let line = |line: &str| {
        let plain: String = line.chars().filter(|c| !unseen(*c)).collect();
        plain.trim_matches(['#', '*', '_', '=', ' ']).to_owned()
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n")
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
    listed: Option<Appearance>,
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
        None => listed.unwrap_or_else(|| super::tone(canvas, text, inferred)),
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
    let Some(slug) = slug.filter(|s| !s.starts_with('.') && is_public_label(s)) else {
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

/// The title and copyright line of a license notice.
fn notice_lines(text: &str) -> (Option<&str>, Option<&str>) {
    let copyright = |s: &str| s.trim_start().starts_with("Copyright") || s.trim_start().starts_with('©');
    let title = text
        .lines()
        .find(|s| !s.trim().is_empty())
        .filter(|s| !copyright(s) && (s.to_ascii_lowercase().contains("license") || s.trim() == "MIT"));
    (title, text.lines().find(|line| copyright(line)))
}

fn credits(table: &mut toml::Table, notice: Option<&[u8]>) -> Result<String, ActionError> {
    let mut parts = vec!["Omarchy".to_owned()];
    parts.extend(label(table, "author")?);
    let license = label(table, "license")?;
    parts.extend(label(table, "credits")?);
    parts.extend(license.clone());
    let mut credit = parts.join(" · ");
    if let Some(bytes) = notice {
        let (title, copyright) = notice_lines(plain_notice(bytes)?);
        for line in title.filter(|_| license.is_none()).into_iter().chain(copyright) {
            let candidate = format!("{credit} · {}", line.trim());
            if is_public_label(line) && is_public_label(&candidate) {
                credit = candidate;
            }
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

/// What someone says about a license.
enum Stated {
    Label(String),
    /// Something that is no safe label, so it has to be read where it stands.
    Elsewhere,
}

/// What this text says about a license, or nothing for a placeholder that names none.
fn stated(text: &str) -> Option<Stated> {
    let text = plain_line(text, MAX_CREDITS)?.replace(" · ", ", ");
    let is_empty = ["NOASSERTION", "NONE", NO_LICENSE]
        .iter()
        .any(|word| text.eq_ignore_ascii_case(word));
    let stated = if is_public_label(&text) {
        Stated::Label(text)
    } else {
        Stated::Elsewhere
    };
    (!is_empty).then_some(stated)
}

/// The license by the first of its sources that names one, or where that source can be read.
fn license(origin: &Origin<'_>, title: Option<&str>, fits: impl Fn(&str) -> bool) -> String {
    let site = origin.listed.and_then(|entry| stated(entry.license.as_deref()?));
    let own = origin.own.get("license");
    let own = own.and_then(|value| value.as_str().map_or(Some(Stated::Elsewhere), stated));
    let file = origin.notice.as_ref().map(|notice| {
        let title = title.and_then(stated).unwrap_or(Stated::Elsewhere);
        (title, notice.file.as_str())
    });
    let first = site.map(|site| (site, PAGES)).or(own.map(|own| (own, FILE))).or(file);
    match first {
        None => NO_LICENSE.to_owned(),
        Some((Stated::Label(label), _)) if fits(&label) => label,
        Some((_, place)) => format!("See {place}"),
    }
}

/// Credits that lead back to the repository and version, which come first and are the only part
/// that [`super::sourced`] trusts, with as much of the rest as fits.
fn sourced_credits(origin: &Origin<'_>) -> String {
    let named = |key| plain_line(origin.own.get(key)?.as_str()?, MAX_CREDITS).filter(|text| is_public_label(text));
    let (author, credited) = (named("author"), named("credits"));
    let owner = origin.project.split('/').next().unwrap_or_default();
    let author = author.or_else(|| {
        let author = origin.listed?.author.clone()?;
        (!author.eq_ignore_ascii_case(owner)).then_some(author)
    });
    let text = origin.notice.as_ref().and_then(|notice| notice.text.as_deref());
    let (title, copyright) = text.map_or_default(notice_lines);
    let commit = origin.commit.get(..12).unwrap_or(origin.commit);
    let source = format!("Omarchy · github.com/{} · {commit}", origin.project);
    let fits = |credits: &String| public_credits_issue(credits).is_none();
    let license = license(origin, title, |label| fits(&format!("{source} · {label}")));
    let mut credits = format!("{source} · {license}");
    for part in [author, credited, copyright.map(|line| line.trim().to_owned())] {
        credits = part
            .map(|part| format!("{credits} · {part}"))
            .filter(fits)
            .unwrap_or(credits);
    }
    credits
}

fn palette(
    bytes: &[u8],
    slug: Option<&str>,
    origin: Option<&Origin<'_>>,
    marker: bool,
    notice: Option<&[u8]>,
    executable: impl IntoIterator<Item = impl std::fmt::Display>,
) -> Result<Palette, ActionError> {
    let mut table = parse(bytes)?;
    let listed = origin.and_then(|origin| origin.listed);
    let (name, credits) = match origin {
        None => (label(&mut table, "name")?, credits(&mut table, notice)?),
        Some(origin) => {
            for said in ["name", "author", "credits", "license"] {
                table.remove(said);
            }
            let own = origin.own.get("name").and_then(toml::Value::as_str);
            let own = own.and_then(|name| plain_line(name, MAX_NAME));
            let name = listed.map(|entry| entry.name.clone()).or(own);
            let name = name.filter(|name| check_name(name).is_ok());
            (name, sourced_credits(origin))
        }
    };
    let name = name.unwrap_or_else(|| display_name(slug));
    let mut inferred = Vec::new();
    let mut mapped = Vec::new();
    let tone = listed.map(|entry| entry.appearance);
    let (tone, colors) = convert(&mut table, marker, tone, &mut inferred, &mut mapped)?;
    let mut skipped = table.keys().cloned().collect::<Vec<_>>();
    skipped.sort();
    skipped.push("All scripts and app settings".into());
    if let Some(notice) = origin.and_then(|origin| origin.notice.as_ref().filter(|notice| notice.text.is_none())) {
        skipped.push(format!("{}, which cannot be read", notice.file));
    }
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

pub(super) fn read(path: &Path) -> Result<super::Imported, ActionError> {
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
    backgrounds(&mut palette, super::entries(&folder)?, |name, limit| {
        super::read(root, &Path::new("backgrounds").join(name), limit).map_err(|_| invalid())
    })?;
    super::imported(palette)
}
