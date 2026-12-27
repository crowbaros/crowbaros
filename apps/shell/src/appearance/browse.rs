// SPDX-License-Identifier: MIT

pub(crate) mod preview;

use self::preview::{Live, Pending};
use crate::{launcher_client::switcher::PictureKey, model::Model, theme::Wallpaper};
use crowbar_actions::appearance::catalog_fingerprint;
use crowbar_protocol::launcher::{ThemeGuide, ThemeHint};
use crowbar_theme::{
    ActiveTheme, Appearance, Theme,
    wallpaper::{Info, Status},
};
use gpui::{App, Entity, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Filter {
    All,
    Favorites,
    Recent,
}

pub(crate) const TONES: [Option<Appearance>; 3] = [None, Some(Appearance::Dark), Some(Appearance::Light)];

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

pub(crate) struct Pin {
    pub info: Option<Info>,
    pub status: Status,
    pub builtin: Wallpaper,
}

impl Pin {
    pub(crate) fn builtin(&self) -> Option<Wallpaper> {
        (self.info.is_none() && self.status.plain.is_none()).then_some(self.builtin)
    }
}

pub(crate) struct Browser {
    pub model: Entity<Model>,
    pub pending: Option<Pending>,
    pub live: Option<Live>,
    last_move: Option<std::time::Instant>,
    pub loading: Option<Task<()>>,
    pub busy: bool,
    pub saving: bool,
    session: std::rc::Rc<()>,
    pub message: Option<String>,
    pub warning: Option<(u64, String)>,
    pub revision: u64,
    pub themes: Vec<Theme>,
    pub saved_id: String,
    pub saved_name: Option<String>,
    pub active: Option<usize>,
    pub edited: bool,
    pub saved_picture: Option<String>,
    pub pin: Option<Pin>,
    pub filter: Filter,
    pub tone: Option<Appearance>,
    pub query: String,
    pub cursor: Option<Choice>,
    pub wallpapers: bool,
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
            c.active
                .identity(model.wallpaper_info.as_ref(), &c.shipped_backgrounds)
                .selected_background()
                .map(str::to_owned)
        });
        let active = Self::saved_index(model);
        let info = model.wallpaper_info.clone();
        let pin = catalog
            .map(|c| (&c.active.wallpaper, c.active.builtin_wallpaper))
            .filter(|(shown, _)| shown.keep)
            .map(|(shown, builtin)| Pin {
                builtin,
                status: Status {
                    revision: model.appearance_revision,
                    origin: info.as_ref().map(|info| info.origin),
                    plain: shown.plain.map(|plain| plain.kind),
                    keep: true,
                    ..Status::default()
                },
                info,
            });
        let edited = catalog.zip(active).is_some_and(|(c, index)| {
            let edition = ActiveTheme::from_theme(&themes[index], None);
            let listed = &themes[index].backgrounds;
            let shown = &c.active.wallpaper;
            let shows_its_picture = shown.keep
                || shown.plain.is_some()
                || shown.source.is_some()
                || c.active
                    .background
                    .as_ref()
                    .map_or(listed.is_empty(), |name| listed.contains(name));
            !shows_its_picture
                || (&edition.theme_name, edition.appearance, &edition.colors)
                    != (&c.active.theme_name, c.active.appearance, &c.active.colors)
        });
        let cursor = active.or_else(|| (!themes.is_empty()).then_some(0)).map(Choice::theme);
        Self {
            model: shared,
            pending: None,
            live: None,
            last_move: None,
            loading: None,
            busy: false,
            saving: false,
            session: std::rc::Rc::default(),
            message: None,
            warning: None,
            revision: model.appearance_revision,
            saved_id,
            saved_name,
            active,
            edited,
            saved_picture,
            pin,
            themes,
            filter: Filter::All,
            tone: None,
            query: String::new(),
            cursor,
            wallpapers,
            hints: Vec::new(),
        }
    }

    pub(crate) fn install(&mut self, guide: ThemeGuide) -> bool {
        if self.revision != guide.revision {
            return false;
        }
        self.adopt(&guide.choices);
        self.hints.iter().all(Option::is_some)
    }

    fn adopt(&mut self, choices: &[ThemeHint]) {
        self.hints = self
            .themes
            .iter()
            .map(|theme| {
                let hint = choices.iter().find(|entry| entry.id == theme.id)?;
                if catalog_fingerprint(theme).ok()? != hint.design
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
    }

    pub(crate) fn hint(&self, index: usize) -> Option<&ThemeHint> {
        self.hints.get(index)?.as_ref()
    }

    pub(crate) fn favorite(&self, index: usize) -> Option<bool> {
        self.hint(index)
            .filter(|_| self.loading.is_none())
            .and_then(|hint| hint.favorite)
    }

    pub(crate) fn mark(&mut self, id: &str, favorite: bool) {
        if let Some(item) = self.hints.iter_mut().flatten().find(|item| item.id == id) {
            item.favorite = Some(favorite);
        }
    }

    fn found(&self, theme: &Theme) -> bool {
        let search = self.query.trim().to_lowercase();
        search.is_empty() || theme.name.to_lowercase().contains(&search) || theme.id.contains(&search)
    }

    pub(crate) fn results(&self) -> Vec<usize> {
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
                (include && self.tone.is_none_or(|tone| tone == theme.appearance) && self.found(theme)).then_some(i)
            })
            .collect::<Vec<_>>();
        if self.filter == Filter::Recent {
            results.sort_by_key(|&i| self.hint(i).and_then(|h| h.recent_rank));
        }
        results
    }

    pub(crate) fn hides_matches(&self) -> bool {
        !self.query.trim().is_empty() && self.results().is_empty() && self.themes.iter().any(|theme| self.found(theme))
    }

    pub(crate) fn scope(&self) -> String {
        let tone = match self.tone {
            None => "",
            Some(Appearance::Dark) => "dark ",
            Some(Appearance::Light) => "light ",
        };
        match self.filter {
            Filter::All => format!("{tone}themes"),
            Filter::Favorites => format!("{tone}favorites"),
            Filter::Recent => format!("recent {tone}themes"),
        }
    }

    pub(crate) fn scope_label(&self) -> Option<String> {
        Some(match (self.filter, self.tone) {
            (Filter::All, None) => return None,
            (Filter::All, Some(tone)) => tone.label().into(),
            (Filter::Favorites, None) => "Favorites".into(),
            (Filter::Favorites, Some(tone)) => format!("{} favorites", tone.label()),
            (Filter::Recent, None) => "Recent".into(),
            (Filter::Recent, Some(tone)) => format!("Recent {}", tone.as_str()),
        })
    }

    pub(crate) fn loading_marks(&self) -> bool {
        let known = !self.hints.is_empty() && self.hints.iter().all(Option::is_some);
        self.filter != Filter::All && self.loading.is_some() && !known
    }

    pub(crate) fn cursor_listed(&self) -> bool {
        self.index().is_some_and(|index| self.results().contains(&index))
    }

    pub(crate) fn narrow(&mut self) {
        self.wallpapers = false;
        self.reselect();
    }

    pub(crate) fn reselect(&mut self) {
        let results = self.results();
        let loading = self.pending.as_ref().map(|pending| &pending.choice);
        self.cursor = loading
            .or(self.live.as_ref().map(|live| &live.choice))
            .filter(|choice| results.contains(&choice.index))
            .cloned()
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
        if self.pin.is_some() {
            return None;
        }
        self.key(index, self.background(index)?)
    }

    pub(crate) fn saved_mark(&self) -> &'static str {
        if self.edited { "Edited" } else { "Saved" }
    }

    pub(crate) fn is_saved(&self, choice: &Choice) -> bool {
        self.active == Some(choice.index)
            && !self.edited
            && (choice.background.is_none() || choice.background == self.saved_picture)
    }
}

pub(crate) fn visible(count: usize, index: usize, limit: usize) -> std::ops::Range<usize> {
    let start = index.saturating_sub(limit / 2).min(count.saturating_sub(limit));
    start..(start + limit).min(count)
}
