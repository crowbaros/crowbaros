// SPDX-License-Identifier: MIT

use super::session::Session;
use crowbar_actions::appearance::library::{LibraryTheme, WorkingTheme, marketplace::MarketTheme};
use crowbar_theme::{Appearance, ThemeColors};
use gpui::ScrollHandle;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum RowId {
    Theme(String),
    New(u32),
}

impl RowId {
    pub(super) fn of(session: &Session) -> Self {
        session
            .theme
            .id()
            .map_or(Self::New(session.number), |id| Self::Theme(id.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub(super) id: RowId,
    pub(super) name: String,
    pub(super) tone: Appearance,
    pub(super) colors: ThemeColors,
    pub(super) edited: bool,
    pub(super) unsaved: bool,
}

#[derive(Default)]
pub(super) struct Library {
    themes: Vec<LibraryTheme>,
    hidden: Vec<LibraryTheme>,
    read: bool,
    pub(super) shows_hidden: bool,
    pub(super) tone: Option<Appearance>,
    pub(super) query: String,
    pub(super) cursor: Option<RowId>,
    pub(super) reveal: bool,
    pub(super) scroll: ScrollHandle,
}

impl Library {
    pub(super) fn refresh(&mut self, library: Vec<LibraryTheme>) {
        (self.hidden, self.themes) = library.into_iter().partition(|entry| entry.hidden);
        self.shows_hidden &= !self.hidden.is_empty();
        self.read = true;
    }

    pub(super) fn read(&self) -> bool {
        self.read
    }

    pub(super) fn themes(&self) -> &[LibraryTheme] {
        &self.themes
    }

    pub(super) fn hidden(&self) -> usize {
        self.hidden.len()
    }

    pub(super) fn entry(&self, id: &str) -> Option<&LibraryTheme> {
        self.themes.iter().find(|entry| entry.theme.id == id)
    }

    pub(super) fn credited(&self, theme: &MarketTheme) -> Option<&str> {
        let entry = self.themes.iter().find(|entry| {
            let credits = entry.theme.credits.as_deref();
            credits.is_some_and(|credits| theme.is_credited_in(credits))
        })?;
        Some(&entry.theme.id)
    }

    pub(super) fn hidden_name(&self, id: &str) -> Option<&str> {
        let entry = self.hidden.iter().find(|entry| entry.theme.id == id)?;
        Some(&entry.theme.name)
    }

    fn shows(&self, name: &str, tone: Appearance) -> bool {
        self.tone.is_none_or(|wanted| wanted == tone) && name.to_lowercase().contains(&self.query.trim().to_lowercase())
    }

    pub(super) fn rows<'a>(&self, sessions: impl Iterator<Item = &'a Session> + Clone) -> Vec<Row> {
        let listed = if self.shows_hidden { &self.hidden } else { &self.themes };
        let made = sessions
            .clone()
            .filter(|session| !self.shows_hidden && (session.is_new() || self.lost(session)))
            .map(|session| Row {
                id: RowId::of(session),
                name: session.title(),
                tone: session.theme.appearance(),
                colors: session.theme.colors(),
                edited: false,
                unsaved: session.holds_work(),
            });
        let themes = listed.iter().map(|entry| {
            let session = sessions
                .clone()
                .find(|session| !self.shows_hidden && session.theme.id() == Some(&entry.theme.id) && session.dirty());
            Row {
                id: RowId::Theme(entry.theme.id.clone()),
                name: session.map_or_else(|| entry.theme.name.clone(), Session::title),
                tone: session.map_or(entry.theme.appearance, |session| session.theme.appearance()),
                colors: session.map_or_else(|| entry.theme.colors.clone(), |session| session.theme.colors()),
                edited: entry.modified,
                unsaved: session.is_some(),
            }
        });
        made.chain(themes)
            .filter(|row| self.shows(&row.name, row.tone))
            .collect()
    }

    pub(super) fn after(&self, id: &str) -> Option<String> {
        let at = self.themes.iter().position(|entry| entry.theme.id == id)?;
        let next = self
            .themes
            .get(at + 1)
            .or_else(|| self.themes.get(at.checked_sub(1)?))?;
        Some(next.theme.id.clone())
    }

    fn lost(&self, session: &Session) -> bool {
        self.read && session.holds_steps() && session.theme.id().is_some_and(|id| self.entry(id).is_none())
    }

    pub(super) fn superseded(&self, theme: &WorkingTheme) -> bool {
        self.read
            && theme
                .id()
                .is_some_and(|id| self.entry(id).map(|entry| entry.theme.version()) != theme.version())
    }

    pub(super) fn name_problem(&self, theme: &WorkingTheme) -> Option<&'static str> {
        if theme.name.trim().is_empty() {
            return Some("Name the theme first.");
        }
        let name = theme.name.trim().to_lowercase();
        let slug = crowbar_theme::slugify(&name);
        let taken = |entry: &LibraryTheme| match theme.id() {
            Some(id) => entry.theme.id != id && entry.theme.name.to_lowercase() == name,
            None => entry.theme.id == slug || entry.theme.name.to_lowercase() == name,
        };
        if self.themes.iter().any(taken) {
            Some("Another theme has this name. Choose a different one.")
        } else {
            self.hidden
                .iter()
                .any(taken)
                .then_some("A hidden theme has this name. Restore it or choose a different one.")
        }
    }
}
