// SPDX-License-Identifier: MIT
use super::{StudioControl as Control, WorkingTheme};
use crowbar_actions::appearance::library::LibraryTheme;
use gpui::{Pixels, ScrollHandle};

pub(super) struct Library {
    themes: Vec<LibraryTheme>,
    deleted: Vec<LibraryTheme>,
    pub(super) hidden: bool,
    pub(super) scroll: ScrollHandle,
    pub(super) view: Option<(Pixels, bool)>,
    pub(super) index: usize,
    pub(super) sidebar: bool,
    pub(super) open: bool,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            themes: Vec::new(),
            deleted: Vec::new(),
            hidden: false,
            scroll: ScrollHandle::new(),
            view: None,
            index: 0,
            sidebar: true,
            open: false,
        }
    }
}

impl Library {
    pub(super) fn standalone(&self) -> bool {
        self.open && !self.sidebar
    }

    pub(super) fn is_empty(&self) -> bool {
        self.themes.is_empty() && self.deleted.is_empty()
    }

    pub(super) fn rows(&self) -> &[LibraryTheme] {
        if self.hidden { &self.deleted } else { &self.themes }
    }

    pub(super) fn deleted(&self) -> usize {
        self.deleted.len()
    }

    pub(super) fn entry(&self, id: &str) -> Option<&LibraryTheme> {
        self.themes.iter().find(|entry| entry.theme.id == id)
    }

    pub(super) fn superseded(&self, theme: &WorkingTheme) -> bool {
        theme
            .id()
            .is_some_and(|id| self.entry(id).map(|entry| entry.theme.version()) != theme.version())
    }

    pub(super) fn name_taken(&self, theme: &WorkingTheme) -> Option<&'static str> {
        let name = theme.name.trim().to_lowercase();
        let slug = crowbar_theme::slugify(&name);
        let taken = |entry: &LibraryTheme| match theme.id() {
            Some(id) => entry.theme.id != id && entry.theme.name.to_lowercase() == name,
            None => entry.theme.id == slug || entry.theme.name.to_lowercase() == name,
        };
        if self.themes.iter().any(taken) {
            Some("Name in use. Choose another.")
        } else {
            self.deleted
                .iter()
                .any(taken)
                .then_some("A hidden theme has this name.")
        }
    }

    pub(super) fn current(&self) -> Control {
        self.rows()
            .get(self.index)
            .map_or(Control::Hidden, |entry| Control::Row(entry.theme.id.clone()))
    }

    pub(super) fn contains(&self, key: &Control) -> bool {
        match key {
            Control::Row(id) => self.rows().iter().any(|entry| entry.theme.id == *id),
            _ => true,
        }
    }

    fn select(&mut self, id: Option<&str>) {
        let last = self.rows().len().saturating_sub(1);
        self.index = id
            .and_then(|id| self.rows().iter().position(|entry| entry.theme.id == id))
            .unwrap_or_else(|| self.index.min(last));
        self.scroll.scroll_to_item(self.index);
    }

    pub(super) fn show(&mut self, hidden: bool, id: Option<&str>) {
        self.hidden = hidden;
        self.index = 0;
        self.select(id);
    }

    pub(super) fn refresh(&mut self, library: Vec<LibraryTheme>, active: &str) {
        let first = self.is_empty();
        let previous = self.rows().get(self.index).map(|entry| entry.theme.id.clone());
        (self.deleted, self.themes) = library.into_iter().partition(|entry| entry.hidden);
        self.hidden &= !self.deleted.is_empty();
        self.select(if first { Some(active) } else { previous.as_deref() });
    }
}
