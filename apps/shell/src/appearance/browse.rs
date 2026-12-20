// SPDX-License-Identifier: MIT

pub(crate) mod preview;

use self::preview::{Live, Pending};
use crate::{launcher_client::switcher::PictureKey, model::Model};
use crowbar_actions::appearance::catalog_fingerprint;
use crowbar_protocol::launcher::{ThemeGuide, ThemeHint};
use crowbar_theme::{
    Theme,
    personalization::{Accent, Accents},
    wallpaper::Info,
};
use gpui::{App, Entity, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Filter {
    All,
    Favorites,
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub index: usize,
    pub background: Option<String>,
}

impl Choice {
    pub(crate) fn theme(index: usize) -> Self {
        Self {
            index,
            background: None,
        }
    }
}

pub(crate) struct Browser {
    pub model: Entity<Model>,
    pub pending: Option<Pending>,
    pub live: Option<Live>,
    last_move: Option<std::time::Instant>,
    pub loading: Option<Task<()>>,
    pub busy: bool,
    session: std::rc::Rc<()>,
    pub message: Option<String>,
    pub warning: Option<(u64, String)>,
    pub revision: u64,
    pub themes: Vec<Theme>,
    pub saved_id: String,
    pub saved_name: Option<String>,
    pub active: Option<usize>,
    pub saved_picture: Option<String>,
    pub pin: Option<Info>,
    pub filter: Filter,
    pub query: String,
    pub cursor: Option<Choice>,
    pub wallpapers: bool,
    pub defaults: bool,
    hints: Vec<Option<ThemeHint>>,
}

impl Browser {
    fn saved_index(model: &Model) -> Option<usize> {
        let catalog = model
            .themes
            .as_ref()
            .filter(|c| c.active_in_catalog && model.trial_sequence.is_none())?;
        catalog.themes.iter().position(|t| t.id == catalog.active.theme_id)
    }

    pub(crate) fn changed(&self, model: &Model) -> bool {
        model.appearance_revision != self.revision
            || model.themes.as_ref().is_some_and(|catalog| {
                catalog.themes != self.themes
                    || model.trial_sequence.is_none()
                        && (self.saved_name.is_none()
                            || self.saved_id != catalog.active.theme_id
                            || self.active != Self::saved_index(model))
            })
    }

    pub(crate) fn new(shared: Entity<Model>, wallpapers: bool, cx: &App) -> Self {
        let model = shared.read(cx);
        let catalog = model.themes.as_ref();
        let themes = catalog.map_or_default(|c| c.themes.clone());
        let saved_id = catalog.map_or_default(|c| c.active.theme_id.clone());
        let saved_name = catalog
            .filter(|_| model.trial_sequence.is_none())
            .map(|c| c.active.theme_name.clone());
        let saved_picture = catalog.and_then(|c| {
            model
                .preferences
                .identity(&c.active, model.wallpaper_info.as_ref(), &c.shipped_backgrounds)
                .selected_background()
                .map(str::to_owned)
        });
        let active = Self::saved_index(model);
        let pin = model
            .wallpaper_info
            .as_ref()
            .filter(|info| info.origin.pinned())
            .cloned();
        let cursor = active.or_else(|| (!themes.is_empty()).then_some(0)).map(Choice::theme);
        Self {
            model: shared,
            pending: None,
            live: None,
            last_move: None,
            loading: None,
            busy: false,
            session: std::rc::Rc::default(),
            message: None,
            warning: None,
            revision: model.appearance_revision,
            saved_id,
            saved_name,
            active,
            saved_picture,
            pin,
            themes,
            filter: Filter::All,
            query: String::new(),
            cursor,
            wallpapers,
            defaults: false,
            hints: Vec::new(),
        }
    }

    pub(crate) fn install(&mut self, guide: ThemeGuide) -> bool {
        if self.revision != guide.revision {
            return false;
        }
        self.hints = self
            .themes
            .iter()
            .map(|theme| {
                let hint = guide.choices.iter().find(|entry| entry.id == theme.id)?;
                let mut checked = theme.clone();
                checked.builtin = !hint.personal_theme;
                if catalog_fingerprint(&checked).ok()? != hint.design
                    || hint
                        .background
                        .as_ref()
                        .is_some_and(|name| !theme.backgrounds.contains(name))
                {
                    return None;
                }
                Some(hint.clone())
            })
            .collect();
        self.hints.iter().all(Option::is_some)
    }

    pub(crate) fn hint(&self, index: usize) -> Option<&ThemeHint> {
        self.hints.get(index)?.as_ref()
    }

    pub(crate) fn accents(&self, index: usize) -> Option<Accents> {
        if self.defaults {
            return None;
        }
        let hint = self.hint(index)?.accent?;
        let [r, g, b] = hint.rgb;
        let color = Accent::from_rgb(r, g, b);
        Some(Accents {
            locked: hint.locked.then_some(color),
            adjustment: (!hint.locked).then_some(color),
        })
    }

    pub(crate) fn mark(&mut self, hint: &ThemeHint, favorite: bool) {
        if let Some(item) = self.hints.iter_mut().flatten().find(|item| item.design == hint.design) {
            item.favorite = Some(favorite);
        }
    }

    pub(crate) fn results(&self) -> Vec<usize> {
        let search = self.query.trim().to_lowercase();
        let mut results = self
            .themes
            .iter()
            .enumerate()
            .filter_map(|(i, theme)| {
                let hint = self.hint(i);
                let include = match self.filter {
                    Filter::All => true,
                    Filter::Favorites => hint.is_some_and(|h| h.favorite == Some(true)),
                    Filter::Recent => hint.is_some_and(|h| h.recent_rank.is_some()),
                };
                (include
                    && (search.is_empty() || theme.name.to_lowercase().contains(&search) || theme.id.contains(&search)))
                .then_some(i)
            })
            .collect::<Vec<_>>();
        if self.filter == Filter::Recent {
            results.sort_by_key(|&i| self.hint(i).and_then(|h| h.recent_rank));
        }
        results
    }

    pub(crate) fn filter(&mut self, filter: Filter, query: String) {
        self.filter = filter;
        self.query = query;
        self.wallpapers = false;
        self.reselect();
    }

    pub(crate) fn reselect(&mut self) {
        let results = self.results();
        self.cursor = self
            .live
            .as_ref()
            .map(|live| live.choice.clone())
            .filter(|c| results.contains(&c.index))
            .or_else(|| self.active.filter(|i| results.contains(i)).map(Choice::theme))
            .or_else(|| results.first().copied().map(Choice::theme));
    }

    pub(crate) fn index(&self) -> Option<usize> {
        self.cursor.as_ref().map(|c| c.index)
    }

    pub(crate) fn background(&self, index: usize) -> Option<&str> {
        let names = &self.themes.get(index)?.backgrounds;
        self.cursor
            .as_ref()
            .filter(|c| c.index == index)
            .and_then(|c| c.background.as_deref())
            .or_else(|| {
                (self.active == Some(index))
                    .then_some(self.saved_picture.as_deref())
                    .flatten()
            })
            .or_else(|| self.hint(index).and_then(|hint| hint.background.as_deref()))
            .filter(|name| names.iter().any(|n| n == name))
            .or_else(|| names.first().map(String::as_str))
    }

    pub(crate) fn key(&self, index: usize, background: &str) -> Option<PictureKey> {
        let hint = self.hint(index)?;
        Some(PictureKey {
            id: hint.id.clone(),
            design: hint.design,
            background: background.into(),
        })
    }

    pub(crate) fn tile_key(&self, index: usize) -> Option<PictureKey> {
        let name = if self.defaults {
            self.themes.get(index)?.backgrounds.first()?.as_str()
        } else {
            if self.pin.is_some() {
                return None;
            }
            self.background(index)?
        };
        self.key(index, name)
    }

    pub(crate) fn is_saved(&self, choice: &Choice) -> bool {
        self.active == Some(choice.index) && (choice.background.is_none() || choice.background == self.saved_picture)
    }
}

pub(crate) fn visible(count: usize, index: usize, limit: usize) -> std::ops::Range<usize> {
    let start = index.saturating_sub(limit / 2).min(count.saturating_sub(limit));
    start..(start + limit).min(count)
}
