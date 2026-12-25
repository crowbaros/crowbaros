// SPDX-License-Identifier: MIT

mod files;
#[cfg(not(any(test, feature = "test-support")))]
mod folders;

use crate::{FONT_MONO, FONT_UI};
use crowbar_theme::typography::{FontName, TextSize, Typography};
pub use files::{FontFiles, NoFont};
use gpui::{App, Font, FontWeight, Pixels, TextSystem, font, px};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typeface {
    pub family: &'static str,
    pub text_size: TextSize,
    /// The text size that line heights given in pixels follow.
    pub leading: TextSize,
}

impl Typeface {
    pub(crate) const fn regular(family: &'static str) -> Self {
        Self {
            family,
            text_size: TextSize::DEFAULT,
            leading: TextSize::DEFAULT,
        }
    }

    pub fn font(self) -> Font {
        font(self.family)
    }

    pub const fn emphasis(self) -> FontWeight {
        FontWeight::SEMIBOLD
    }

    /// A size designed beside 13 px body text, at the person's text size.
    pub fn px(self, designed: f32) -> Pixels {
        px(self.text_size.scale(designed))
    }

    /// A line height designed beside 13 px body text, at the size this face's lines follow.
    pub fn line(self, designed: f32) -> Pixels {
        px(self.leading.scale(designed))
    }
}

/// The two families text is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Families {
    pub interface: &'static str,
    pub mono: &'static str,
}

/// What the desktop uses a font for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontRole {
    Interface,
    Monospace,
}

impl FontRole {
    pub const ALL: [Self; 2] = [Self::Interface, Self::Monospace];

    pub fn of(self, fonts: Typography) -> FontName {
        match self {
            Self::Interface => fonts.interface,
            Self::Monospace => fonts.monospace,
        }
    }

    /// The font CrowbarOS carries for it.
    pub const fn bundled(self) -> &'static str {
        match self {
            Self::Interface => FONT_UI,
            Self::Monospace => FONT_MONO,
        }
    }
}

const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What came of looking for a font the person chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontState {
    Ready,
    /// No such font is installed. The bundled one is drawn.
    Missing,
    /// It lacks characters the interface needs, or is too tall or too uneven for its role.
    Unusable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    role: FontRole,
    family: &'static str,
    state: FontState,
    given: Option<u64>,
    stale: bool,
}

impl Entry {
    fn new(role: FontRole, name: FontName, state: FontState, given: Option<u64>) -> Self {
        Self {
            role,
            family: interned(name),
            state,
            given,
            stale: false,
        }
    }
}

/// The fonts this program looked for, and which of them it can draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontBook(Arc<[Entry]>);

impl gpui::Global for FontBook {}

#[derive(Default)]
struct Search {
    chosen: Typography,
    looking: BTreeMap<(FontRole, FontName), bool>,
}

impl gpui::Global for Search {}

fn interned(name: FontName) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = names.get(name.as_str()) {
        return known;
    }
    let kept: &'static str = Box::leak(name.as_str().into());
    names.insert(kept);
    kept
}

impl FontBook {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// The families to draw, with the bundled one wherever the chosen one is not usable here.
    pub fn shown(&self, fonts: Typography) -> Families {
        let family = |role: FontRole| {
            let chosen = self
                .entry(role, role.of(fonts))
                .filter(|entry| entry.state == FontState::Ready);
            chosen.map_or(role.bundled(), |entry| entry.family)
        };
        Families {
            interface: family(FontRole::Interface),
            mono: family(FontRole::Monospace),
        }
    }

    /// What is known of a font, or None while it is looked for.
    pub fn state(&self, role: FontRole, name: FontName) -> Option<FontState> {
        if name.as_str() == role.bundled() {
            return Some(FontState::Ready);
        }
        self.entry(role, name).map(|entry| entry.state)
    }

    fn entry(&self, role: FontRole, name: FontName) -> Option<Entry> {
        self.entry_of(role, name.as_str())
    }

    fn entry_of(&self, role: FontRole, family: &str) -> Option<Entry> {
        self.0
            .iter()
            .copied()
            .find(|entry| entry.role == role && entry.family == family)
    }

    /// Look for the chosen fonts this program does not draw yet, in the background. Their files are
    /// read if they were installed after it started, and its windows are drawn again with them.
    pub fn follow(fonts: Typography, cx: &mut App) {
        cx.default_global::<Search>().chosen = fonts;
        for role in FontRole::ALL {
            Self::look_for(role, role.of(fonts), cx);
        }
        #[cfg(not(any(test, feature = "test-support")))]
        folders::follow(cx);
    }

    /// Look again for the chosen fonts after a font came, went or changed. One that is gone gives
    /// way to the bundled one, and one whose files changed is drawn as it is now.
    pub fn look_again(cx: &mut App) {
        let mut book = Self::current(cx);
        if book.0.iter().any(|entry| !entry.stale) {
            book.0 = book.0.iter().map(|entry| Entry { stale: true, ..*entry }).collect();
            cx.set_global(book);
        }
        let search = cx.default_global::<Search>();
        search.looking.values_mut().for_each(|again| *again = true);
        let chosen = search.chosen;
        for role in FontRole::ALL {
            Self::look_for(role, role.of(chosen), cx);
        }
    }

    /// Look for one font as [`follow`](Self::follow) does, such as one that was just installed.
    pub fn look_for(role: FontRole, name: FontName, cx: &mut App) {
        let book = Self::current(cx);
        let known = book.entry(role, name);
        let settled = known.is_some_and(|entry| !entry.stale && entry.state != FontState::Missing);
        if settled || name.as_str() == role.bundled() {
            return;
        }
        let looking = &mut cx.default_global::<Search>().looking;
        if looking.contains_key(&(role, name)) {
            return;
        }
        looking.insert((role, name), false);
        let text = cx.text_system().clone();
        let files = FontFiles::of(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let mut wait = LOOK_AGAIN_AFTER;
            let mut known = known;
            loop {
                let (text, files) = (text.clone(), files.clone());
                let look = move || find(&text, &files, role, name, known);
                let found = executor
                    .spawn(async move { catch_unwind(AssertUnwindSafe(look)) })
                    .await
                    .unwrap_or_else(|_| Some(Entry::new(role, name, FontState::Unusable, None)));
                let done = cx.update(|cx| {
                    let search = cx.default_global::<Search>();
                    let again = search.looking.insert((role, name), false).unwrap_or_default();
                    let wanted = role.of(search.chosen) == name;
                    if found.is_some() && !again || found.is_none() && !wanted {
                        search.looking.remove(&(role, name));
                    }
                    if let Some(entry) = found {
                        Self::record(entry, cx);
                    }
                    found.is_some() && !again || found.is_none() && !wanted
                });
                if done {
                    return;
                }
                known = found.or(known);
                if found.is_none() {
                    executor.timer(wait).await;
                    wait = (wait * 2).min(LONGEST_WAIT);
                }
            }
        })
        .detach();
    }

    fn record(entry: Entry, cx: &mut App) {
        let book = Self::current(cx);
        let known = book.entry_of(entry.role, entry.family);
        if known == Some(entry) {
            return;
        }
        let others = book
            .0
            .iter()
            .copied()
            .filter(|known| (known.role, known.family) != (entry.role, entry.family));
        let next = Self(others.chain([entry]).collect());
        cx.set_global(next);
        if known.is_none_or(|known| (known.state, known.given) != (entry.state, entry.given)) {
            cx.refresh_windows();
        }
    }
}

fn digest(files: &[Vec<u8>]) -> u64 {
    let mut hasher = DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

fn find(text: &TextSystem, files: &FontFiles, role: FontRole, name: FontName, known: Option<Entry>) -> Option<Entry> {
    let there = || text.all_font_names().iter().any(|known| known == name.as_str());
    let entry = |state, given| Some(Entry::new(role, name, state, given));
    let mut given = known.and_then(|known| known.given);
    if known.is_some() || !there() {
        let found = match files.read(name) {
            Ok(found) => found,
            Err(NoFont::NotNow) => return None,
            Err(NoFont::Missing) => return entry(FontState::Missing, given),
            Err(NoFont::Unusable) => return entry(FontState::Unusable, given),
        };
        let now = digest(&found);
        if given != Some(now) && text.add_fonts(found.into_iter().map(Cow::Owned).collect()).is_err() {
            return entry(FontState::Unusable, given);
        }
        given = Some(now);
    }
    let usable = [FontWeight::NORMAL, FontWeight::SEMIBOLD, FontWeight::BOLD]
        .into_iter()
        .all(|weight| {
            let mut face = font(interned(name));
            face.weight = weight;
            draws(text, &face, role)
        });
    let state = if usable { FontState::Ready } else { FontState::Unusable };
    entry(state, given)
}

fn draws(text: &TextSystem, face: &Font, role: FontRole) -> bool {
    let id = text.resolve_font(face);
    if text
        .get_font_for_id(id)
        .is_none_or(|actual| actual.family != face.family)
        || text.units_per_em(id) == 0
    {
        return false;
    }
    let em = px(15.);
    let height = text.ascent(id, em) - text.descent(id, em);
    if !(px(10.)..=em * 1.5).contains(&height) {
        return false;
    }
    let Ok(zero) = text.advance(id, em, '0') else {
        return false;
    };
    let even = role == FontRole::Monospace;
    (' '..='~').chain("é·…".chars()).all(|ch| {
        text.advance(id, em, ch)
            .is_ok_and(|size| size.width > px(0.) && size.width <= px(30.) && (!even || size.width == zero.width))
    })
}

#[cfg(test)]
mod tests;
