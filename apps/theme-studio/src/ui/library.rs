// SPDX-License-Identifier: MIT
use super::{Draft, Section, StudioControl as Control};
use crowbar_actions::appearance::drafts::DraftSummary;
use crowbar_theme::Theme;
use gpui::{Pixels, ScrollHandle};
use std::sync::Arc;

pub(super) struct Library {
    pub(super) themes: Vec<Theme>,
    pub(super) drafts: Vec<Arc<DraftSummary>>,
    drafts_available: bool,
    pub(super) section: Section,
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
            drafts: Vec::new(),
            drafts_available: false,
            section: Section::Themes,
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

    pub(super) fn needs_copy(&self, draft: &Draft) -> bool {
        self.drafts_available && draft.id().is_some() && !self.drafts.iter().any(|row| draft.matches_saved(row))
    }

    pub(super) fn row_count(&self) -> usize {
        match self.section {
            Section::Themes => self.themes.len(),
            Section::Drafts => self.drafts.len(),
        }
    }

    fn row_id(&self, i: usize) -> Option<&str> {
        match self.section {
            Section::Themes => self.themes.get(i).map(|t| t.id.as_str()),
            Section::Drafts => self.drafts.get(i).map(|d| d.info.id.as_str()),
        }
    }

    pub(super) fn has_artwork(&self) -> bool {
        self.section == Section::Drafts && self.drafts.get(self.index).is_some_and(|row| row.info.artwork)
    }

    pub(super) fn request(&self) -> Option<&str> {
        if self.section != Section::Drafts {
            return None;
        }
        self.drafts.get(self.index)?.info.suggestion.as_deref()
    }

    pub(super) fn suggestions(&self, index: usize) -> std::ops::Range<usize> {
        let Some(request) = self.drafts.get(index).and_then(|row| row.info.suggestion.as_ref()) else {
            return 0..0;
        };
        let same = |i: usize| self.drafts[i].info.suggestion.as_ref() == Some(request);
        let start = (0..index).rev().take_while(|&i| same(i)).last().unwrap_or(index);
        let count = self.drafts[index..]
            .iter()
            .take_while(|row| row.info.suggestion.as_ref() == Some(request))
            .count();
        start..index + count
    }

    pub(super) fn current(&self) -> Control {
        self.row_id(self.index)
            .map(|id| Control::Row(self.section, id.to_owned()))
            .unwrap_or(Control::Section(self.section))
    }

    pub(super) fn contains(&self, key: &Control) -> bool {
        match key {
            Control::Dismiss => self.request().is_some(),
            Control::Suggestion(slot) => self.request().is_some() && *slot < self.suggestions(self.index).len(),
            Control::Row(Section::Themes, id) => self.themes.iter().any(|t| t.id == *id),
            Control::Row(Section::Drafts, id) => self.drafts.iter().any(|d| d.info.id == *id),
            _ => true,
        }
    }

    pub(super) fn reveal(&mut self, section: Section, id: Option<&str>) {
        self.section = section;
        self.index = (0..self.row_count()).find(|&i| self.row_id(i) == id).unwrap_or(0);
        self.scroll.scroll_to_top_of_item(self.index);
    }

    pub(super) fn refresh(
        &mut self,
        themes: Vec<Theme>,
        drafts: Result<Vec<DraftSummary>, String>,
        active: &str,
    ) -> Option<String> {
        let previous = self.row_id(self.index).map(str::to_owned);
        let first = self.themes.is_empty();
        self.themes = themes;
        self.drafts_available = drafts.is_ok();
        let warning = match drafts {
            Ok(mut list) => {
                list.sort_by_cached_key(|row| match &row.info.suggestion {
                    _ if row.info.artwork => (0, String::new()),
                    Some(_) => (1, row.info.id.clone()),
                    None => (2, String::new()),
                });
                self.drafts = list.into_iter().map(Arc::new).collect();
                None
            }
            Err(reason) => Some(reason),
        };
        if first && !self.drafts.is_empty() {
            self.section = Section::Drafts;
        }
        let selected = previous
            .as_deref()
            .or((self.section == Section::Themes).then_some(active));
        self.reveal(self.section, selected);
        warning
    }
}
