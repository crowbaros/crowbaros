// SPDX-License-Identifier: MIT

use super::{ActionError, Imported, MAX_FIELDS, MAX_KEY, Mapping, Palette, label, on_accent, rgb};
use crowbar_theme::{
    color::Rgb,
    editing::{Group, Role},
    extract, hex, mix,
    validation::public_label_issue,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

const LABELS: [&str; 4] = ["name", "author", "credits", "license"];
const COLORS: [&str; 6] = [
    "background",
    "foreground",
    "cursor-color",
    "cursor-text",
    "selection-background",
    "selection-foreground",
];

#[derive(Default)]
struct Theme<'a> {
    labels: BTreeMap<&'a str, String>,
    colors: BTreeMap<&'a str, &'a str>,
    slots: BTreeMap<u8, u32>,
    skipped: BTreeSet<&'a str>,
}

fn malformed() -> ActionError {
    ActionError::invalid_input("Choose one Ghostty theme with background, foreground and key = value lines.")
}

fn index(text: &str) -> Result<u8, ActionError> {
    let invalid = || ActionError::invalid_input("Use an index from 0 to 255.");
    let (digits, base) = [("0b", 2), ("0o", 8), ("0x", 16)]
        .into_iter()
        .find_map(|(prefix, base)| text.strip_prefix(prefix).map(|digits| (digits, base)))
        .unwrap_or((text, 10));
    if digits.starts_with('+') {
        return Err(invalid());
    }
    u8::from_str_radix(digits, base).map_err(|_| invalid())
}

fn metadata(line: &str) -> Option<(&'static str, &str)> {
    let (key, value) = line.strip_prefix('#')?.split_once(':')?;
    let key = key.trim_matches(' ');
    let key = if key.eq_ignore_ascii_case("theme") {
        "name"
    } else {
        LABELS.into_iter().find(|id| key.eq_ignore_ascii_case(id))?
    };
    Some((key, value))
}

fn parse(bytes: &[u8]) -> Result<Theme<'_>, ActionError> {
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with("#!") {
        return Err(malformed());
    }
    let mut theme = Theme::default();
    let mut fields = 0;
    for line in text.lines() {
        if line.contains(|ch: char| {
            ch.is_control() && ch != '\t' || matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }) {
            return Err(malformed());
        }
        let line = line.trim_start_matches([' ', '\t']);
        if let Some((key, value)) = metadata(line) {
            theme.credit(key, value)?;
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(malformed)?;
        let key = key.trim_end_matches([' ', '\t']);
        if key.is_empty()
            || key.len() > MAX_KEY
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(malformed());
        }
        let value = value.trim_matches([' ', '\t']);
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        if key == "palette" {
            let (slot, color) = value
                .split_once('=')
                .ok_or_else(|| ActionError::invalid_input("Use palette = index=#RRGGBB in a Ghostty theme."))?;
            let slot = index(slot.trim_matches([' ', '\t']))?;
            let color = rgb(&format!("palette {slot}"), color.trim_matches([' ', '\t']))?;
            if theme.slots.insert(slot, color).is_some() {
                return Err(ActionError::invalid_input(format!("Use index {slot} only once.")));
            }
            continue;
        }
        fields += 1;
        if fields > MAX_FIELDS {
            return Err(ActionError::invalid_input(
                "Use at most 128 Ghostty settings besides palette entries.",
            ));
        }
        if LABELS.contains(&key) {
            theme.credit(key, value)?;
        } else if COLORS.contains(&key) {
            if theme.colors.insert(key, value).is_some() {
                return Err(ActionError::invalid_input(format!("Give {key} only once.")));
            }
        } else {
            theme.skipped.insert(key);
        }
    }
    Ok(theme)
}

fn ranges(indices: impl Iterator<Item = u8>) -> String {
    let mut groups = Vec::new();
    let mut indices = indices.peekable();
    while let Some(start) = indices.next() {
        let mut end = start;
        while let Some(next) = indices.next_if(|&i| end.checked_add(1) == Some(i)) {
            end = next;
        }
        groups.push(if end == start {
            start.to_string()
        } else {
            format!("{start}–{end}")
        });
    }
    groups.join(", ")
}

impl<'a> Theme<'a> {
    fn credit(&mut self, key: &'a str, value: &str) -> Result<(), ActionError> {
        if self.labels.insert(key, label(value.trim_matches(' '))?).is_some() {
            return Err(ActionError::invalid_input(format!("Give the Ghostty {key} only once.")));
        }
        Ok(())
    }

    fn required(&self, key: &str) -> Result<u32, ActionError> {
        let value = self
            .colors
            .get(key)
            .ok_or_else(|| ActionError::invalid_input(format!("Set {key} = #RRGGBB.")))?;
        rgb(key, value)
    }

    fn mapping(&self, selected_text: Option<u32>) -> Mapping {
        let mut desktop = "Background → Canvas · Foreground → Text".to_owned();
        if self.colors.contains_key("cursor-color") {
            desktop.push_str(" · Cursor → Accent");
        }
        if self.colors.contains_key("cursor-text") {
            desktop.push_str(" · Cursor text → On accent");
        }
        if self.colors.contains_key("selection-background") {
            desktop.push_str(" · Selection → Line and Selection");
        }
        let slots = ranges(self.slots.range(..16).map(|(&i, _)| i));
        let mut terminal = if slots.is_empty() {
            "ANSI 0–15 from Natural.".to_owned()
        } else {
            format!("ANSI {slots} from palette.")
        };
        terminal.push_str(" Selection text follows Text for contrast.");
        if let Some(value) = selected_text {
            let source = match self.colors.get("selection-foreground").copied() {
                Some("cell-foreground") => "cell-foreground ≈",
                Some("cell-background") => "cell-background ≈",
                _ => "selection text",
            };
            let _ = write!(terminal, " Original {source} {}.", hex(value));
        }
        Mapping { desktop, terminal }
    }

    fn skipped(&self) -> Vec<String> {
        let mut skipped: Vec<_> = self.skipped.iter().copied().map(str::to_owned).collect();
        let extra = ranges(self.slots.range(16..).map(|(&i, _)| i));
        if !extra.is_empty() {
            skipped.push(if extra.len() <= 128 {
                format!("palette {extra}")
            } else {
                format!("Extended palette ({} entries)", self.slots.range(16..).count())
            });
        }
        skipped
    }

    fn identity(&self, path: &Path) -> (String, String, String) {
        let named = self.labels.get("name");
        let name = named.cloned().unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.starts_with('.') && public_label_issue(s).is_none())
                .map_or("Imported colors", str::trim)
                .to_owned()
        });
        let mut source = format!("Ghostty · {name}");
        let mut credits = vec![named.cloned().unwrap_or_else(|| "Ghostty".into())];
        for key in ["author", "credits", "license"] {
            if let Some(value) = self.labels.get(key) {
                credits.push(value.clone());
            }
        }
        if credits.len() == 1 {
            source.push_str(" · No credit supplied");
        }
        (name, source, credits.join(" · "))
    }

    fn import(mut self, path: &Path) -> Result<Imported, ActionError> {
        let canvas = self.required("background")?;
        let text = self.required("foreground")?;
        let mut inferred = Vec::new();
        let tone = super::tone(canvas, text, &mut inferred);
        let mut cell = |key: &str| {
            let Some(&value) = self.colors.get(key) else {
                return Ok(None);
            };
            let color = match value {
                "cell-foreground" => text,
                "cell-background" => canvas,
                _ => return rgb(key, value).map(Some),
            };
            if key != "selection-foreground" {
                inferred.push(format!("{key} from {value}"));
            }
            Ok(Some(color))
        };
        let cursor = cell("cursor-color")?;
        let cursor_text = cell("cursor-text")?;
        let selection = cell("selection-background")?;
        let selected_text = cell("selection-foreground")?;
        if selected_text.is_some() {
            self.skipped.insert("selection-foreground");
        }
        let accent = cursor.unwrap_or_else(|| match self.slots.get(&4) {
            Some(&blue) => {
                inferred.push("Accent from slot 4".into());
                blue
            }
            None => {
                inferred.push("Accent from Text".into());
                text
            }
        });
        let mut colors = extract::palette_from_accent(accent, tone);
        colors.canvas = canvas;
        colors.text = text;
        colors.accent = accent;
        colors.focus = accent;
        colors.on_accent = cursor_text.unwrap_or_else(|| {
            inferred.push("On accent".into());
            on_accent(accent)
        });
        colors.surface = mix(canvas, text, 0.06);
        colors.surface_elevated = mix(colors.surface, text, 0.06);
        colors.muted = if let Some(&muted) = self.slots.get(&8) {
            inferred.push("Muted from slot 8".into());
            muted
        } else {
            inferred.push("Muted from Canvas and Text".into());
            mix(canvas, text, 0.68)
        };
        colors.line = selection.unwrap_or_else(|| {
            inferred.push("Line and Selection".into());
            mix(canvas, text, 0.4)
        });
        colors.details.selection = selection.map(Rgb::from_color);
        for (&i, &color) in self.slots.range(..16) {
            colors.ansi[usize::from(i)] = color;
        }
        colors.danger = colors.ansi[1];
        colors.success = colors.ansi[2];
        colors.warning = colors.ansi[3];
        inferred.push(
            "Surface, Elevated, Focus from Accent, Danger from slot 1, Success from slot 2, Warning from slot 3".into(),
        );
        inferred.push("Hover, Pressed and syntax colors".into());
        let missing = ranges((0..16).filter(|i| !self.slots.contains_key(i)));
        if !missing.is_empty() {
            inferred.push(format!("ANSI {missing}"));
        }
        let (name, source, credits) = self.identity(path);
        let mut imported = super::imported(Palette {
            source,
            name,
            credits,
            mapping: Some(self.mapping(selected_text)),
            tone,
            colors,
            inferred,
            skipped: self.skipped(),
            pictures: Vec::new(),
        })?;
        let slots = Group::Terminal
            .roles()
            .filter(|role| role.ansi_index().is_some_and(|i| self.slots.contains_key(&(i as u8))));
        super::independent(&mut imported.theme, slots.chain(cursor_text.map(|_| Role::OnAccent)));
        Ok(imported)
    }
}

pub(super) fn read(path: &Path) -> Result<Imported, ActionError> {
    let bytes = super::palette_bytes(path, "Ghostty")?;
    parse(&bytes)?.import(path)
}
