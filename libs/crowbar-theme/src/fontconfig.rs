// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of Fontconfig: its programs and their arguments, the reader of what they
//! print, and the one file CrowbarOS writes for it.
//!
//! Nothing here runs a process. A caller runs [`LIST_PATH`] or [`SCAN_PATH`] itself.

mod folders;

use crate::typography::{FontName, Typography};
pub use folders::FontFolders;
use std::{fmt::Write as _, path::PathBuf};

/// The person's own fonts, in their home.
pub const PERSONAL_FONTS: &str = ".local/share/fonts";

/// The program that lists the fonts installed for the person who runs it.
pub const LIST_PATH: &str = "/usr/bin/fc-list";
/// The program that reads the fonts in one file, installed or not.
pub const SCAN_PATH: &str = "/usr/bin/fc-scan";

const FORMAT: &str = "%{family[0]}\t%{spacing}\t%{weight}\t%{slant}\t%{variable}\t%{file}\n";
const NAMES: &str = "%{family}\n";
const REGULAR: f32 = 80.;
const DUAL_SPACING: u32 = 90;
const SEMIBOLD: f32 = 180.;
const BOLD: f32 = 200.;

/// The arguments that make [`LIST_PATH`] print every font that covers English.
pub fn list_args() -> [String; 3] {
    [format!("--format={FORMAT}"), "--".into(), ":lang=en".into()]
}

/// The arguments that make [`LIST_PATH`] print the fonts of one family.
pub fn family_args(name: FontName) -> [String; 3] {
    [
        format!("--format={FORMAT}"),
        "--".into(),
        format!(":family={}", pattern(name)),
    ]
}

/// The arguments that make [`SCAN_PATH`] print the fonts in the file named after them, each with
/// every name it goes by.
pub fn scan_args() -> [String; 2] {
    [format!("--format={FORMAT}{NAMES}"), "--".into()]
}

/// Whether any font in what [`SCAN_PATH`] printed goes by the name of a bundled one, in any language.
pub fn names_a_bundled_font(printed: &str) -> bool {
    printed.split([',', '\t', '\n']).any(|name| {
        [FontName::INTERFACE, FontName::MONOSPACE]
            .iter()
            .any(|bundled| bundled.as_str().eq_ignore_ascii_case(name.trim()))
    })
}

pub(crate) fn pattern(name: FontName) -> String {
    name.as_str().replace('-', "\\-")
}

/// One font, as Fontconfig describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub family: FontName,
    pub file: PathBuf,
    /// Whether every character is as wide as the next.
    pub monospace: bool,
    /// Whether it carries the symbols of Nerd Fonts.
    pub symbols: bool,
    pub italic: bool,
    pub weight: f32,
    pub variable: bool,
}

/// The fonts in what a program printed. A font whose name CrowbarOS cannot use is left out.
pub fn read_faces(printed: &str) -> Vec<Face> {
    printed.lines().filter_map(read_face).collect()
}

fn read_face(line: &str) -> Option<Face> {
    let mut fields = line.splitn(6, '\t');
    let family = FontName::new(fields.next()?).ok()?;
    let spacing = fields.next()?.parse::<u32>().unwrap_or(0);
    let weight = fields.next()?.parse().unwrap_or(REGULAR);
    let italic = fields.next()?.parse::<u32>().is_ok_and(|slant| slant > 0);
    let variable = fields.next()? == "True";
    let file = fields.next().filter(|file| file.starts_with('/'))?.into();
    let words = || family.as_str().split([' ', '-']);
    let propo = words().any(|word| matches!(word, "Propo" | "NFP"));
    Some(Face {
        family,
        file,
        monospace: !propo && (spacing >= DUAL_SPACING || words().any(|word| word == "Mono")),
        symbols: family.as_str().contains("Nerd Font") || words().any(|word| matches!(word, "NF" | "NFM" | "NFP")),
        italic,
        weight,
        variable,
    })
}

/// The files a program draws one family from: the faces nearest to regular, semibold and bold, upright
/// and then italic, regular first.
pub fn files_to_draw(faces: &[Face], family: FontName) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for italic in [false, true] {
        for wanted in [REGULAR, SEMIBOLD, BOLD] {
            let nearest = faces
                .iter()
                .filter(|face| face.family == family && face.italic == italic)
                .min_by(|a, b| (a.weight - wanted).abs().total_cmp(&(b.weight - wanted).abs()));
            if let Some(face) = nearest
                && !files.contains(&face.file)
            {
                files.push(face.file.clone());
            }
        }
    }
    files
}

/// Whether these bytes begin as a TrueType or OpenType font or a collection of them does.
pub fn is_font(bytes: &[u8]) -> bool {
    let kinds: [&[u8]; 4] = [b"\0\x01\0\0", b"OTTO", b"true", b"ttcf"];
    kinds.iter().any(|kind| bytes.starts_with(kind))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Generic {
    SansSerif,
    Monospace,
}

impl Generic {
    pub(crate) const ALL: [Self; 2] = [Self::SansSerif, Self::Monospace];

    pub(crate) fn names(self) -> &'static [&'static str] {
        match self {
            Self::SansSerif => &["sans-serif", "system-ui"],
            Self::Monospace => &["monospace"],
        }
    }

    fn font(self, fonts: Typography) -> FontName {
        match self {
            Self::SansSerif => fonts.interface,
            Self::Monospace => fonts.monospace,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Include {
    pub(crate) name: String,
    pub(crate) in_config: bool,
}

fn without_comments(text: &str) -> Option<String> {
    let mut parts = text.split("<!--");
    let mut plain = parts.next()?.to_owned();
    for part in parts {
        plain.push_str(part.split_once("-->")?.1);
    }
    Some(plain)
}

fn unescaped(text: &str) -> Option<String> {
    let mut parts = text.split('&');
    let mut plain = parts.next()?.to_owned();
    for part in parts {
        let (name, rest) = part.split_once(';')?;
        plain.push(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "apos" => '\'',
            "quot" => '"',
            _ => return None,
        });
        plain.push_str(rest);
    }
    Some(plain)
}

fn elements(text: &str) -> Option<Vec<(String, String)>> {
    let plain = without_comments(text)?;
    if plain.contains("<![CDATA[") || plain.contains("<!ENTITY") {
        return None;
    }
    let tags = plain.split('<').skip(1).filter_map(|part| part.split_once('>'));
    tags.map(|(tag, content)| (!tag.contains('&')).then_some((tag.to_owned(), unescaped(content)?)))
        .collect()
}

fn element_name(tag: &str) -> &str {
    let end = |ch: char| ch.is_whitespace() || ch == '/';
    tag.char_indices()
        .skip(1)
        .find(|&(_, ch)| end(ch))
        .map_or(tag, |(at, _)| &tag[..at])
}

fn attribute<'a>(tag: &'a str, wanted: &str) -> Option<&'a str> {
    let mut rest = &tag[element_name(tag).len()..];
    while let Some((name, value)) = rest.split_once('=') {
        let value = value.trim_start();
        let quote = value.chars().next().filter(|quote| "\"'".contains(*quote))?;
        let (value, after) = value[1..].split_once(quote)?;
        if name.trim() == wanted {
            return Some(value.trim());
        }
        rest = after;
    }
    None
}

#[derive(Default)]
struct Rule {
    sets_family: bool,
    of_one_family: bool,
    in_equality: bool,
}

impl Rule {
    fn reaches_any_family(&self) -> bool {
        self.sets_family && !self.of_one_family
    }

    fn read(&mut self, tag: &str, content: &str) {
        let of_family = || attribute(tag, "name") == Some("family");
        match element_name(tag) {
            "edit" => self.sets_family |= of_family(),
            "test" => self.in_equality = of_family() && attribute(tag, "compare").is_none_or(|compare| compare == "eq"),
            "/test" => self.in_equality = false,
            "string" => self.of_one_family |= self.in_equality && !content.trim().is_empty(),
            _ => {}
        }
    }
}

fn has_a_rule_for_any_family(elements: &[(String, String)]) -> bool {
    let mut rule = None;
    elements.iter().any(|(tag, content)| match element_name(tag) {
        "match" => {
            let of_patterns = attribute(tag, "target").is_none_or(|target| target == "pattern");
            rule = of_patterns.then(Rule::default);
            false
        }
        "/match" => rule.take().is_some_and(|rule| rule.reaches_any_family()),
        _ => {
            if let Some(rule) = &mut rule {
                rule.read(tag, content);
            }
            false
        }
    })
}

pub(crate) fn includes(text: &str) -> Option<Vec<Include>> {
    let found = elements(text)?.into_iter().filter_map(|(tag, name)| {
        let attributes = tag.strip_prefix("include")?;
        let opens = attributes.is_empty() || attributes.starts_with(char::is_whitespace);
        (opens && !name.is_empty() && !attributes.ends_with('/')).then(|| Include {
            name,
            in_config: attributes.contains("xdg"),
        })
    });
    Some(found.collect())
}

pub(crate) fn spoken_of(texts: &[String]) -> Vec<Generic> {
    let mut spoken = Vec::new();
    for text in texts {
        let Some(elements) = elements(text) else {
            return Generic::ALL.into();
        };
        if has_a_rule_for_any_family(&elements) {
            return Generic::ALL.into();
        }
        for (_, content) in elements {
            let name = content.split_whitespace().collect::<String>().to_lowercase();
            spoken.extend(
                Generic::ALL
                    .into_iter()
                    .filter(|generic| generic.names().contains(&name.as_str())),
            );
        }
    }
    Generic::ALL
        .into_iter()
        .filter(|generic| spoken.contains(generic))
        .collect()
}

pub(crate) fn render(fonts: Typography, own: &[Generic]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
         <!-- Generated by CrowbarOS from the fonts in Appearance. -->\n\
         <fontconfig>\n",
    );
    for generic in Generic::ALL.into_iter().filter(|generic| !own.contains(generic)) {
        let font = generic.font(fonts);
        for name in generic.names() {
            let _ = writeln!(
                out,
                "  <alias binding=\"same\">\n    <family>{name}</family>\n    <prefer><family>{font}</family></prefer>\n  </alias>"
            );
        }
    }
    out.push_str("</fontconfig>\n");
    out
}
