// SPDX-License-Identifier: MIT

use super::{ActionError, MAX_FIELDS, MAX_KEY, MAX_PALETTE, Palette, invalid, label, local, on_accent, rgb};
use crowbar_theme::{Appearance, ThemeColors, color::Rgb, details::Details};
use std::{collections::BTreeMap, path::Path};

fn malformed() -> ActionError {
    ActionError::invalid_input("Choose one Base16 or Base24 YAML scheme with a name and a complete palette.")
}

fn scalar(value: &str) -> Result<String, ActionError> {
    let (text, rest) = if value.starts_with('"') {
        let mut input = serde_json::Deserializer::from_str(value).into_iter::<String>();
        let text = input.next().ok_or_else(malformed)?.map_err(|_| malformed())?;
        (text, &value[input.byte_offset()..])
    } else if let Some(mut tail) = value.strip_prefix('\'') {
        let mut text = String::new();
        loop {
            let (part, next) = tail.split_once('\'').ok_or_else(malformed)?;
            text.push_str(part);
            let Some(more) = next.strip_prefix('\'') else {
                break (text, next);
            };
            text.push('\'');
            tail = more;
        }
    } else {
        let plain = value
            .split_once(" #")
            .map_or(value, |(text, _)| text)
            .trim_end_matches(' ');
        if plain.is_empty()
            || plain.starts_with(['!', '&', '*', '|', '>', '[', ']', '{', '}', '%', '@', '#', '\x60', ','])
            || plain.contains(": ")
            || plain.ends_with(':')
            || plain.starts_with("- ")
            || plain.starts_with("? ")
            || matches!(plain, "-" | "?" | "~" | "null" | "Null" | "NULL")
        {
            return Err(malformed());
        }
        return Ok(plain.to_owned());
    };
    if !rest.is_empty() && !comment(rest) {
        return Err(malformed());
    }
    Ok(text)
}

fn marker(line: &str, token: &str) -> bool {
    line.strip_prefix(token)
        .is_some_and(|rest| rest.is_empty() || comment(rest))
}

fn comment(rest: &str) -> bool {
    rest.starts_with(' ') && rest.trim_start_matches(' ').starts_with('#')
}

fn field(row: &str) -> Result<(&str, &str), ActionError> {
    let (key, value) = row.split_once(':').ok_or_else(malformed)?;
    let key = key.trim_end_matches(' ');
    if key.is_empty()
        || key.len() > MAX_KEY
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || (!value.is_empty() && !value.starts_with(' '))
    {
        return Err(malformed());
    }
    Ok((key, value.trim_start_matches(' ')))
}

fn color_key(key: &str) -> bool {
    key.starts_with("base") && key.len() == 6
}

fn fields(bytes: &[u8]) -> Result<BTreeMap<String, String>, ActionError> {
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with("#!")
        || text
            .lines()
            .any(|line| line.contains(char::is_control) || line.contains(['\u{2028}', '\u{2029}']))
    {
        return Err(malformed());
    }
    let mut lines = text
        .lines()
        .map(|line| line.trim_end_matches(' '))
        .filter(|line| !line.is_empty() && !line.trim_start_matches(' ').starts_with('#'))
        .peekable();
    lines.next_if(|line| marker(line, "---"));
    let mut fields = BTreeMap::new();
    let mut in_palette = false;
    let mut color_depth = None;
    while let Some(line) = lines.next() {
        if marker(line, "...") && lines.peek().is_none() {
            break;
        }
        if fields.len() >= MAX_FIELDS {
            return Err(malformed());
        }
        let row = line.trim_start_matches(' ');
        let depth = line.len() - row.len();
        let (key, value) = field(row)?;
        if depth == 0 {
            in_palette = key == "palette";
        } else if !in_palette || !color_key(key) {
            return Err(malformed());
        }
        let key = if color_key(key) {
            if *color_depth.get_or_insert(depth) != depth {
                return Err(malformed());
            }
            format!("base{}", key[4..].to_ascii_uppercase())
        } else {
            key.to_owned()
        };
        let value = if key == "palette" {
            if !value.is_empty() && !value.starts_with('#') {
                return Err(malformed());
            }
            String::new()
        } else {
            scalar(value)?
        };
        if fields.insert(key, value).is_some() {
            return Err(malformed());
        }
    }
    if fields.remove("palette").is_some() && color_depth == Some(0) {
        return Err(malformed());
    }
    Ok(fields)
}

fn colors<const N: usize>(
    fields: &mut BTreeMap<String, String>,
    system: &str,
    start: usize,
) -> Result<[u32; N], ActionError> {
    let mut values = [0; N];
    for (i, color) in values.iter_mut().enumerate() {
        let key = format!("base{:02X}", start + i);
        let text = fields
            .remove(&key)
            .ok_or_else(|| ActionError::invalid_input(format!("The {system} scheme needs {key}.")))?;
        *color = rgb(&key, &text)?;
    }
    Ok(values)
}

fn convert(base: [u32; 16], extended: Option<[u32; 8]>) -> ThemeColors {
    let ink = |index: usize| Some(Rgb::from_color(base[index]));
    let mut palette = ThemeColors {
        canvas: base[0],
        surface: base[1],
        surface_elevated: base[2],
        text: base[5],
        muted: base[4],
        line: base[3],
        accent: base[0xd],
        on_accent: on_accent(base[0xd]),
        focus: base[0xc],
        danger: base[8],
        warning: base[0xa],
        success: base[0xb],
        ansi: [0, 8, 0xb, 0xa, 0xd, 0xe, 0xc, 6, 3, 8, 0xb, 0xa, 0xd, 0xe, 0xc, 7].map(|i| base[i]),
        details: Details {
            selection: ink(2),
            comment: ink(3),
            keyword: ink(0xe),
            string: ink(0xb),
            number: ink(9),
            punctuation: ink(0xf),
            ..Details::LINKED
        },
    };
    if let Some([elevated, ink, red, yellow, green, cyan, blue, magenta]) = extended {
        palette.surface_elevated = elevated;
        palette.on_accent = ink;
        palette.focus = base[6];
        palette.ansi[7] = base[5];
        palette.ansi[9..15].copy_from_slice(&[red, green, yellow, blue, magenta, cyan]);
    }
    palette
}

fn keep_independent_colors(draft: &mut super::Draft) -> Result<(), ActionError> {
    use crowbar_theme::editing::{Group, Role};

    let colors = draft.colors();
    for role in Group::Terminal.roles().chain([Role::OnAccent, Role::Focus]) {
        draft
            .plan
            .set(draft.variant, role, Rgb::from_color(role.rgb(&colors)))
            .map_err(ActionError::invalid_input)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum System {
    Base16,
    Base24,
}

fn system(fields: &mut BTreeMap<String, String>, requested: Option<System>) -> Result<System, ActionError> {
    let declared = match fields.remove("system").as_deref() {
        Some("base16") => Some(System::Base16),
        Some("base24") => Some(System::Base24),
        None => None,
        _ => return Err(malformed()),
    };
    if requested.is_some() && declared.is_some() && requested != declared {
        return Err(ActionError::invalid_input(
            "Choose the same format as the scheme’s system field.",
        ));
    }
    Ok(requested.or(declared).unwrap_or_else(|| {
        if (0x10..=0x17).any(|slot| fields.contains_key(&format!("base{slot:02X}"))) {
            System::Base24
        } else {
            System::Base16
        }
    }))
}

pub(super) fn read(path: &Path, requested: Option<System>) -> Result<super::Draft, ActionError> {
    let path = local(path)?;
    let root = path.parent().ok_or_else(invalid)?;
    let file = Path::new(path.file_name().ok_or_else(invalid)?);
    let (_, bytes) = super::read(root, file, MAX_PALETTE).map_err(|_| {
        ActionError::invalid_input("Choose a regular YAML file up to 256 KiB, without links or executable permissions.")
    })?;
    let mut fields = fields(&bytes)?;
    let system = system(&mut fields, requested)?;
    let title = match system {
        System::Base16 => "Base16",
        System::Base24 => "Base24",
    };
    let name = match (fields.remove("scheme"), fields.remove("name")) {
        (Some(name), None) | (None, Some(name)) => label(&name)?,
        _ => return Err(malformed()),
    };
    let mut credits = vec![name.clone()];
    for key in ["author", "credits", "license"] {
        if let Some(text) = fields.remove(key) {
            credits.push(label(&text)?);
        }
    }
    let mut source = format!("{title} · {name}");
    if credits.len() == 1 {
        source.push_str(" · No credit supplied");
    }
    let base = colors(&mut fields, title, 0)?;
    let extended = match system {
        System::Base16 => None,
        System::Base24 => Some(colors(&mut fields, title, 16)?),
    };
    if let Some(key) = fields.keys().find(|key| color_key(key)) {
        return Err(ActionError::invalid_input(format!("{title} has no color named {key}.")));
    }
    let mut inferred = Vec::new();
    let tone = match fields.remove("variant").as_deref() {
        Some("dark") => Appearance::Dark,
        Some("light") => Appearance::Light,
        None => super::tone(base[0], base[5], &mut inferred),
        _ => return Err(malformed()),
    };
    let mapping = match system {
        System::Base16 => {
            inferred.push("Elevated, Line, Accent, On accent, Focus, Hover, Pressed, Danger, Warning, Success, Punctuation and ANSI colors".into());
            None
        }
        System::Base24 => {
            inferred.push("Line, Accent, Hover, Pressed, Danger, Warning, Success and Punctuation".into());
            Some(super::Mapping {
                desktop: "base10 → Elevated · base11 → On accent · base06 → Focus".into(),
                terminal:
                    "ANSI 7 (white) uses base05. ANSI 9–14 use base12, base14, base13, base16, base17 and base15."
                        .into(),
            })
        }
    };
    let mut draft = super::draft(Palette {
        source,
        mapping,
        name,
        credits: credits.join(" · "),
        tone,
        colors: convert(base, extended),
        inferred,
        skipped: fields.into_keys().collect(),
        pictures: Vec::new(),
    })?;
    if system == System::Base24 {
        keep_independent_colors(&mut draft)?;
    }
    Ok(draft)
}
