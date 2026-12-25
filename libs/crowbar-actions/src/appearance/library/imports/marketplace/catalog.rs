// SPDX-License-Identifier: MIT

use super::{MAX_NAME, Trouble, address::is_slug};
use crate::{appearance::hex, text::plain_line};
use crowbar_theme::{Appearance, ThemeColors, extract, mix, parse_hex, store::releases::Remote};
use serde::{Deserialize, de};
use serde_json::value::RawValue;
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fmt,
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};

const SCHEMA: u32 = 1;
const MAX_THEMES: usize = 10_000;
const MAX_LISTED: usize = 16 * 1024;
const MAX_TAGS: usize = 8;
const MAX_TAG: usize = 32;
const RECENT: Duration = Duration::from_secs(60 * 60);

/// One theme of the marketplace, from its list. Every text is plain and short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketTheme {
    slug: String,
    name: String,
    author: String,
    appearance: Appearance,
    tags: Vec<String>,
    project: String,
    commit: String,
    stars: u32,
    added: String,
    featured: bool,
    has_video: bool,
    background: u32,
    foreground: u32,
    accent: u32,
    title: String,
    words: String,
    colors: OnceLock<ThemeColors>,
}

#[derive(Deserialize)]
struct Head {
    schema_version: Option<u32>,
}

#[derive(Deserialize)]
struct List {
    themes: Themes,
}

/// The sound themes of a list, each once. Reading ends at the first theme too many.
enum Themes {
    Whole(Vec<MarketTheme>),
    TooMany,
}

impl<'de> Deserialize<'de> for Themes {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(ThemesVisitor)
    }
}

struct ThemesVisitor;

impl<'de> de::Visitor<'de> for ThemesVisitor {
    type Value = Themes;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of themes")
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut list: A) -> Result<Themes, A::Error> {
        let (mut themes, mut slugs, mut count) = (Vec::new(), BTreeSet::new(), 0);
        while let Some(listed) = list.next_element::<&RawValue>()? {
            count += 1;
            if count > MAX_THEMES {
                while list.next_element::<de::IgnoredAny>()?.is_some() {}
                return Ok(Themes::TooMany);
            }
            let theme = MarketTheme::read(listed.get());
            themes.extend(theme.filter(|theme| slugs.insert(theme.slug.clone())));
        }
        Ok(Themes::Whole(themes))
    }
}

#[derive(Deserialize)]
struct Listed {
    slug: String,
    name: String,
    repo: String,
    mode: Appearance,
    commit: String,
    author: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    stars: u32,
    #[serde(default)]
    added_at: String,
    #[serde(default)]
    featured: bool,
    #[serde(default)]
    has_video: bool,
    background: String,
    foreground: String,
    accent: String,
}

/// The format an answer names, unless it is later than the one that is known here.
pub(super) fn format_of(body: &[u8]) -> Result<Option<u32>, Trouble> {
    let head: Head = serde_json::from_slice(body).map_err(|_| Trouble::Unreadable)?;
    match head.schema_version {
        Some(later) if later > SCHEMA => Err(Trouble::Newer),
        format => Ok(format),
    }
}

pub(super) fn name(text: &str, slug: &str) -> String {
    plain_line(text, MAX_NAME).unwrap_or_else(|| slug.to_owned())
}

impl MarketTheme {
    fn read(listed: &str) -> Option<Self> {
        if listed.len() > MAX_LISTED {
            return None;
        }
        let listed: Listed = serde_json::from_str(listed).ok()?;
        if !is_slug(&listed.slug) || !hex(&listed.commit, 40) {
            return None;
        }
        let project = Remote::github_project(&listed.repo)?.to_owned();
        let name = name(&listed.name, &listed.slug);
        let author = plain_line(&listed.author, MAX_NAME)?;
        let tags: Vec<_> = listed
            .tags
            .iter()
            .filter_map(|tag| plain_line(tag, MAX_TAG))
            .take(MAX_TAGS)
            .collect();
        let title = name.to_lowercase();
        let spaced = |text: &str| text.replace(['-', '_', '.'], " ").to_lowercase();
        let words = [
            title.clone(),
            listed.slug.clone(),
            spaced(&listed.slug),
            author.to_lowercase(),
            tags.join(" ").to_lowercase(),
            spaced(&tags.join(" ")),
        ]
        .join("\n");
        Some(Self {
            background: parse_hex(&listed.background).ok()?,
            foreground: parse_hex(&listed.foreground).ok()?,
            accent: parse_hex(&listed.accent).ok()?,
            slug: listed.slug,
            name,
            author,
            appearance: listed.mode,
            tags,
            project,
            commit: listed.commit,
            stars: listed.stars,
            added: plain_line(&listed.added_at, 10).unwrap_or_default(),
            featured: listed.featured,
            has_video: listed.has_video,
            title,
            words,
            colors: OnceLock::new(),
        })
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    pub fn stars(&self) -> u32 {
        self.stars
    }

    pub fn featured(&self) -> bool {
        self.featured
    }

    pub fn has_video(&self) -> bool {
        self.has_video
    }

    pub(in super::super) fn project(&self) -> &str {
        &self.project
    }

    pub fn repository(&self) -> String {
        format!("https://github.com/{}", self.project)
    }

    pub(super) fn commit(&self) -> &str {
        &self.commit
    }

    /// Whether these [credits](crowbar_theme::Theme::credits) name this theme's repository.
    pub fn is_credited_in(&self, credits: &str) -> bool {
        super::super::sourced(credits).is_some_and(|source| source.project.eq_ignore_ascii_case(&self.project))
    }

    /// A palette to draw the theme with before anything else of it is here. The list has three of
    /// its colors, and the others are derived.
    pub fn colors(&self) -> &ThemeColors {
        self.colors.get_or_init(|| self.derive())
    }

    fn derive(&self) -> ThemeColors {
        let (canvas, text) = (self.background, self.foreground);
        ThemeColors {
            canvas,
            surface: mix(canvas, text, 0.06),
            surface_elevated: mix(canvas, text, 0.12),
            text,
            muted: mix(canvas, text, 0.68),
            line: mix(canvas, text, 0.3),
            accent: self.accent,
            on_accent: super::super::on_accent(self.accent),
            focus: self.accent,
            ..extract::palette_from_accent(self.accent, self.appearance)
        }
    }
}

/// The marketplace's list, featured themes first, then the ones with the most stars.
#[derive(Clone, Debug)]
pub struct Catalog {
    themes: Arc<[MarketTheme]>,
    etag: Option<String>,
    confirmed: SystemTime,
}

impl Catalog {
    pub(super) fn read(body: &[u8], etag: Option<String>) -> Result<Self, Trouble> {
        if format_of(body)? != Some(SCHEMA) {
            return Err(Trouble::Unreadable);
        }
        let list: List = serde_json::from_slice(body).map_err(|_| Trouble::Unreadable)?;
        let mut themes = match list.themes {
            Themes::Whole(themes) if !themes.is_empty() => themes,
            Themes::Whole(_) => return Err(Trouble::Unreadable),
            Themes::TooMany => return Err(Trouble::TooLarge),
        };
        themes.sort_by(|a, b| {
            let rank = |theme: &MarketTheme| (Reverse(theme.featured), Reverse(theme.stars));
            rank(a)
                .cmp(&rank(b))
                .then_with(|| b.added.cmp(&a.added))
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.slug.cmp(&b.slug))
        });
        Ok(Self {
            themes: themes.into(),
            etag,
            confirmed: SystemTime::now(),
        })
    }

    pub(super) fn confirmed_at(self, confirmed: SystemTime) -> Self {
        Self { confirmed, ..self }
    }

    pub(super) fn confirmed(&self) -> Self {
        self.clone().confirmed_at(SystemTime::now())
    }

    pub(super) fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    pub fn themes(&self) -> &[MarketTheme] {
        &self.themes
    }

    /// Whether both came from the same answer of the site.
    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.themes, &other.themes)
    }

    /// How long ago the site last confirmed this list, or nothing if the clock was set back since.
    pub fn age(&self) -> Option<Duration> {
        self.confirmed.elapsed().ok()
    }

    /// Whether the list needs no new request yet.
    pub fn is_recent(&self) -> bool {
        self.age().is_some_and(|age| age < RECENT)
    }

    pub(super) fn called(&self, name: &str) -> Vec<&MarketTheme> {
        let name = plain_line(name, MAX_NAME).map(|name| name.to_lowercase());
        let same = |theme: &&MarketTheme| Some(&theme.title) == name.as_ref();
        self.themes.iter().filter(same).collect()
    }

    /// The places in [`Self::themes`] of those that have every word in their name, author or tags,
    /// the ones with all of them in the name first.
    pub fn find(&self, query: &str, appearance: Option<Appearance>) -> Vec<usize> {
        let query = query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let found = |theme: &MarketTheme| {
            appearance.is_none_or(|tone| tone == theme.appearance)
                && words.iter().all(|word| theme.words.contains(word))
        };
        let named = |theme: &MarketTheme| words.iter().all(|word| theme.title.contains(word));
        let places = || self.themes.iter().enumerate().filter(|(_, theme)| found(theme));
        places()
            .filter(|(_, theme)| named(theme))
            .chain(places().filter(|(_, theme)| !named(theme)))
            .map(|(place, _)| place)
            .collect()
    }
}
