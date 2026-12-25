use serde_json::Value;
use std::cmp::Reverse;
use url::Url;

const MOST_ICONS_READ: usize = 64;
const DRAWN_EDGE: u32 = 512;
const TOUCH_ICON_EDGE: u32 = 180;
const PLAIN_ICON_EDGE: u32 = 32;
const LONGEST_CHARACTER_NAME: usize = 8;
const BETWEEN_A_TITLES_PARTS: [&str; 7] = [" | ", " – ", " — ", " - ", " · ", " • ", " » "];

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Icon {
    pub(super) at: Url,
    edge: u32,
    is_cut_to_a_shape: bool,
}

impl Icon {
    pub(super) fn rank(&self) -> (bool, Reverse<u32>) {
        let edge = if self.edge > crowbar_actions::apps::MAX_ICON_SOURCE_EDGE {
            0
        } else {
            self.edge.min(DRAWN_EDGE)
        };
        (self.is_cut_to_a_shape, Reverse(edge))
    }
}

#[derive(Debug, Default)]
pub(super) struct Page {
    pub(super) names: Vec<String>,
    pub(super) manifest: Option<Url>,
    pub(super) icons: Vec<Icon>,
}

impl Page {
    pub(super) fn add_manifest(&mut self, at: &Url, manifest: Option<Value>) {
        let Some(manifest) = manifest else {
            return;
        };
        let names = ["short_name", "name"]
            .into_iter()
            .filter_map(|key| text(&manifest, key));
        self.names.splice(0..0, names);
        let icons = manifest.get("icons").and_then(Value::as_array);
        for icon in icons.into_iter().flatten().take(MOST_ICONS_READ) {
            let Some(source) = text(icon, "src").and_then(|src| at.join(&src).ok()) else {
                continue;
            };
            if is_svg(text(icon, "type").as_deref(), &source) {
                continue;
            }
            let purpose = text(icon, "purpose").unwrap_or_else(|| "any".into());
            let has = |word: &str| purpose.split_ascii_whitespace().any(|named| named == word);
            if has("any") || has("maskable") {
                self.icons.push(Icon {
                    edge: edge(text(icon, "sizes").as_deref(), PLAIN_ICON_EDGE),
                    at: source,
                    is_cut_to_a_shape: !has("any"),
                });
            }
        }
    }
}

fn text(of: &Value, key: &str) -> Option<String> {
    of.get(key)?.as_str().map(str::to_string)
}

fn is_svg(kind: Option<&str>, at: &Url) -> bool {
    kind.is_some_and(|kind| kind.to_ascii_lowercase().contains("svg"))
        || at.path().to_ascii_lowercase().ends_with(".svg")
}

fn edge(sizes: Option<&str>, otherwise: u32) -> u32 {
    let sizes = sizes.unwrap_or_default();
    sizes
        .split_ascii_whitespace()
        .filter_map(|size| size.split(['x', 'X']).next()?.parse().ok())
        .max()
        .unwrap_or(otherwise)
}

pub(super) fn read(at: &Url, html: &str) -> Page {
    let mut base = None;
    let mut links = Vec::new();
    let mut named: [Option<String>; 3] = Default::default();
    let mut title = None;
    let mut tags = Tags { rest: html };
    while let Some(tag) = tags.next() {
        match tag.name.as_str() {
            "script" | "style" | "textarea" => {
                tags.text_of(&tag.name);
            }
            "title" => {
                let text = tags.text_of(&tag.name);
                title.get_or_insert_with(|| decoded(text));
            }
            "base" => base = base.or_else(|| at.join(&tag.get("href")?).ok()),
            "link" => links.push(tag),
            "meta" => {
                let place = match tag
                    .get("name")
                    .or_else(|| tag.get("property"))
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "application-name" => 0,
                    "apple-mobile-web-app-title" => 1,
                    "og:site_name" => 2,
                    _ => continue,
                };
                named[place] = named[place].take().or_else(|| tag.get("content"));
            }
            _ => {}
        }
    }
    let base = base.as_ref().unwrap_or(at);
    let mut page = Page {
        names: named.into_iter().flatten().collect(),
        ..Page::default()
    };
    page.names.extend(title.as_deref().map(shortest_part));
    for link in links {
        let relation = link.get("rel").unwrap_or_default().to_ascii_lowercase();
        let is = |word: &str| relation.split_ascii_whitespace().any(|named| named == word);
        let Some(at) = link.get("href").and_then(|href| base.join(&href).ok()) else {
            continue;
        };
        if is("manifest") {
            page.manifest.get_or_insert(at);
            continue;
        }
        let otherwise = if is("apple-touch-icon") || is("apple-touch-icon-precomposed") {
            TOUCH_ICON_EDGE
        } else if is("icon") {
            PLAIN_ICON_EDGE
        } else {
            continue;
        };
        if page.icons.len() < MOST_ICONS_READ && !is_svg(link.get("type").as_deref(), &at) {
            page.icons.push(Icon {
                edge: edge(link.get("sizes").as_deref(), otherwise),
                at,
                is_cut_to_a_shape: false,
            });
        }
    }
    page
}

fn shortest_part(title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts = vec![title.as_str()];
    for between in BETWEEN_A_TITLES_PARTS {
        parts = parts.into_iter().flat_map(|part| part.split(between)).collect();
    }
    let shown = parts.into_iter().map(str::trim).filter(|part| !part.is_empty());
    shown
        .rev()
        .min_by_key(|part| part.chars().count())
        .unwrap_or_default()
        .to_string()
}

struct Tag<'a> {
    name: String,
    attributes: Vec<(&'a str, &'a str)>,
}

impl Tag<'_> {
    fn get(&self, name: &str) -> Option<String> {
        let (_, value) = self
            .attributes
            .iter()
            .find(|(named, _)| named.eq_ignore_ascii_case(name))?;
        Some(decoded(value).trim().to_string())
    }
}

struct Tags<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            self.skip_to('<')?;
            if let Some(comment) = self.rest.strip_prefix("!--") {
                self.rest = comment.split_once("-->").map_or("", |(_, after)| after);
            } else if self.rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
                let name = self.take_until(|c| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
                return Some(Tag {
                    name: name.to_ascii_lowercase(),
                    attributes: self.attributes(),
                });
            }
        }
    }
}

impl<'a> Tags<'a> {
    fn skip_to(&mut self, wanted: char) -> Option<()> {
        self.rest = self.rest.split_once(wanted)?.1;
        Some(())
    }

    fn take_until(&mut self, is_end: impl Fn(char) -> bool) -> &'a str {
        let (taken, rest) = self.rest.split_at(self.rest.find(is_end).unwrap_or(self.rest.len()));
        self.rest = rest;
        taken
    }

    fn attributes(&mut self) -> Vec<(&'a str, &'a str)> {
        let mut attributes = Vec::new();
        loop {
            self.take_until(|c| !c.is_ascii_whitespace() && c != '/');
            if self.rest.is_empty() || self.rest.starts_with('>') {
                return attributes;
            }
            let name = self.take_until(|c| c.is_ascii_whitespace() || matches!(c, '=' | '/' | '>'));
            self.take_until(|c| !c.is_ascii_whitespace());
            let value = match self.rest.strip_prefix('=') {
                Some(value) => {
                    self.rest = value;
                    self.value()
                }
                None => "",
            };
            attributes.push((name, value));
        }
    }

    fn value(&mut self) -> &'a str {
        self.take_until(|c| !c.is_ascii_whitespace());
        let Some(quote) = self.rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            return self.take_until(|c| c.is_ascii_whitespace() || c == '>');
        };
        self.rest = &self.rest[1..];
        let value = self.take_until(|c| c == quote);
        self.rest = self.rest.strip_prefix(quote).unwrap_or(self.rest);
        value
    }

    fn text_of(&mut self, name: &str) -> &'a str {
        if self.skip_to('>').is_none() {
            return "";
        }
        let end = format!("</{name}");
        let at = self
            .rest
            .as_bytes()
            .windows(end.len())
            .position(|there| there.eq_ignore_ascii_case(end.as_bytes()));
        let (text, rest) = self.rest.split_at(at.unwrap_or(self.rest.len()));
        self.rest = rest;
        text
    }
}

fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let end = after.bytes().take(LONGEST_CHARACTER_NAME + 1).position(|b| b == b';');
        match end.and_then(|end| Some((character(&after[..end])?, &after[end + 1..]))) {
            Some((character, after)) => {
                out.push(character);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "middot" => '·',
        "bull" => '•',
        "raquo" => '»',
        "reg" => '®',
        "trade" => '™',
        _ => return None,
    })
}
