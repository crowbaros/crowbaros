// SPDX-License-Identifier: MIT

use super::{Hit, ItemKind, LauncherItem, Query, items::Domain, search, usage};
use crate::{
    appearance::browse::{Browser, preview::Live},
    model::Model,
};
use crowbar_theme::{Appearance, Theme};
use gpui::App;

fn family(id: &str) -> (&str, &str) {
    let (id, contrast) = id
        .rsplit_once('-')
        .filter(|(_, suffix)| matches!(*suffix, "hard" | "soft"))
        .unwrap_or((id, ""));
    for variant in [
        "-dark",
        "-light",
        "-daylight",
        "-black",
        "-paper",
        "-mono",
        "-latte",
        "-frappe",
        "-macchiato",
        "-mocha",
        "-classic",
        "-alucard",
        "-main",
        "-moon",
        "-dawn",
        "-storm",
    ] {
        if let Some(base) = id.strip_suffix(variant) {
            return (base, contrast);
        }
    }
    (id, contrast)
}

fn paired(themes: &[Theme], active: Option<usize>, tone: Appearance) -> Option<usize> {
    let current = active.and_then(|i| themes.get(i));
    if current.is_some_and(|theme| theme.appearance == tone) {
        return active;
    }
    let saved = current.map(|theme| family(&theme.id));
    let fallback = format!("nullkeel-{}", tone.as_str());
    themes
        .iter()
        .enumerate()
        .filter(|(_, theme)| theme.appearance == tone)
        .min_by_key(|(_, theme)| {
            let variant = family(&theme.id);
            (
                saved != Some(variant),
                saved.is_none_or(|s| s.0 != variant.0),
                theme.id != fallback,
            )
        })
        .map(|(i, _)| i)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    Apply,
    Customize,
    Favorite(bool),
    Studio,
}

impl Command {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Apply => "Apply theme",
            Self::Customize => "Customize in Studio Settings",
            Self::Favorite(true) => "Favorite",
            Self::Favorite(false) => "Unfavorite",
            Self::Studio => "Open in Theme Studio",
        }
    }
}

pub(super) enum Primary<'a> {
    Done,
    Keep(&'a Live),
    Preview,
}

impl Primary<'_> {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Keep(_) => "keep",
            Self::Preview => "preview",
        }
    }
}

pub(super) struct Themes {
    pub browser: Browser,
    pub parent: Option<String>,
    pub(super) highlighted: Option<usize>,
    pub(super) requested: bool,
}

impl Themes {
    pub(super) fn new(model: gpui::Entity<Model>, cx: &App) -> Self {
        Self {
            browser: Browser::new(model, false, cx),
            parent: None,
            highlighted: None,
            requested: false,
        }
    }

    pub(super) fn index(&self, item: &LauncherItem) -> Option<usize> {
        match &item.kind {
            ItemKind::Theme(id) => self.browser.themes.iter().position(|theme| theme.id == *id),
            ItemKind::Tone(tone) => paired(&self.browser.themes, self.browser.active, *tone),
            _ => None,
        }
    }

    pub(super) fn primary(&self, index: usize, cx: &App) -> Primary<'_> {
        if self.browser.active == Some(index) {
            Primary::Done
        } else if let Some(live) = self.browser.displayed(cx).filter(|live| live.choice.index == index) {
            Primary::Keep(live)
        } else {
            Primary::Preview
        }
    }

    pub(super) fn commands(&self, item: &LauncherItem) -> [Command; 4] {
        let favorite = self
            .index(item)
            .and_then(|index| self.browser.hint(index))
            .and_then(|hint| hint.favorite);
        [
            Command::Apply,
            Command::Customize,
            Command::Favorite(favorite != Some(true)),
            Command::Studio,
        ]
    }

    pub(super) fn enabled(&self, item: &LauncherItem, command: Command, cx: &App) -> bool {
        let Some(index) = self.index(item) else { return false };
        let browser = &self.browser;
        let m = browser.model.read(cx);
        if browser.busy || browser.changed(m) {
            return false;
        }
        match command {
            Command::Apply | Command::Customize => match self.primary(index, cx) {
                Primary::Done => m.trial_sequence.is_none(),
                Primary::Keep(_) => true,
                Primary::Preview => false,
            },
            Command::Favorite(value) => browser.hint(index).is_some_and(|hint| hint.favorite == Some(!value)),
            Command::Studio => true,
        }
    }

    pub(super) fn cancel(&mut self, cx: &mut App) {
        self.highlighted = None;
        self.browser.cancel(cx);
        self.browser.message = None;
    }

    pub(super) fn ranked(&self, items: &[LauncherItem], text: &str, model: &Model) -> Vec<Hit> {
        let query = Query {
            text: text.trim(),
            domain: Some(Domain::Theme),
        };
        let mut matches = search::ranked(items, &query, &model.launcher_history.usage, usage::now());
        if query.text.is_empty() {
            matches.sort_by_key(|hit| self.index(&items[hit.index]) != self.browser.active);
        }
        matches
    }
}

impl Themes {
    pub(super) fn description(&self, item: &LauncherItem) -> Option<String> {
        let index = self.index(item)?;
        let theme = &self.browser.themes[index];
        let mut parts = vec![if matches!(item.kind, ItemKind::Tone(_)) {
            theme.name.as_str()
        } else {
            theme.appearance.label()
        }];
        if self.browser.active == Some(index) {
            parts.push("Active");
        }
        if self.browser.hint(index).is_some_and(|hint| hint.favorite == Some(true)) {
            parts.push("Favorite");
        }
        Some(parts.join(" · "))
    }

    pub(super) fn status(&self, cx: &App) -> Option<&str> {
        let browser = &self.browser;
        if let Some((_, warning)) = &browser.warning {
            return Some(warning);
        }
        if browser.busy {
            return Some("Applying choice…");
        }
        self.highlighted?;
        if let Some(message) = &browser.message {
            return Some(message);
        }
        if browser.pending.is_some() || browser.live.is_some() && browser.displayed(cx).is_none() {
            return Some("Loading preview…");
        }
        None
    }
}

pub(super) fn swatch(theme: &Theme, line: u32, size: f32) -> gpui::Div {
    use gpui::{div, prelude::*, px, rgb};
    let c = &theme.colors;
    div()
        .size(px(size))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(line))
        .overflow_hidden()
        .flex()
        .children([c.canvas, c.accent, c.text].map(|color| div().flex_1().h_full().bg(rgb(color))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::builtin::{nord, nullkeel_dark, nullkeel_light};

    #[test]
    fn switching_tone_preserves_contrast_when_the_family_offers_multiple_choices() {
        let mut catalog = Vec::new();
        for contrast in ["", "-soft", "-hard"] {
            for mut theme in [nullkeel_light(), nullkeel_dark()] {
                theme.id = format!("gruvbox-{}{contrast}", theme.appearance.as_str());
                catalog.push(theme);
            }
        }
        for i in 0..catalog.len() {
            let partner = i ^ 1;
            assert_eq!(paired(&catalog, Some(i), catalog[partner].appearance), Some(partner));
        }
    }

    #[test]
    fn quick_actions_choose_the_requested_tone_and_prefer_the_current_family_in_either_direction() {
        for (dark, light) in [
            ("afterglow", "afterglow-daylight"),
            ("dusk", "dusk-daylight"),
            ("ember", "ember-daylight"),
            ("evergreen", "evergreen-daylight"),
            ("glacier", "glacier-daylight"),
            ("graphite", "graphite-daylight"),
            ("porcelain-dark", "porcelain"),
            ("catppuccin-frappe", "catppuccin-latte"),
            ("catppuccin-macchiato", "catppuccin-latte"),
            ("catppuccin-mocha", "catppuccin-latte"),
            ("dracula-classic", "dracula-alucard"),
            ("gruvbox-dark-hard", "gruvbox-light-hard"),
            ("nord", "nord-light"),
            ("one-dark", "one-light"),
            ("rose-pine-main", "rose-pine-dawn"),
            ("rose-pine-moon", "rose-pine-dawn"),
            ("solarized-dark", "solarized-light"),
            ("tokyo-night", "tokyo-night-light"),
            ("tokyo-night-storm", "tokyo-night-light"),
        ] {
            let mut catalog = [
                nullkeel_dark(),
                nullkeel_light(),
                Theme {
                    id: dark.into(),
                    ..nord()
                },
                Theme {
                    id: light.into(),
                    ..nullkeel_light()
                },
            ];
            for _ in 0..catalog.len() {
                for active in 0..catalog.len() {
                    for tone in [Appearance::Dark, Appearance::Light] {
                        let selected = paired(&catalog, Some(active), tone).unwrap();
                        assert_eq!(catalog[selected].appearance, tone);
                        assert_eq!(family(&catalog[active].id), family(&catalog[selected].id));
                        if catalog[active].appearance == tone {
                            assert_eq!(selected, active);
                        }
                    }
                }
                catalog.rotate_left(1);
            }
        }
        let catalog = [nord(), nullkeel_light()];
        assert_eq!(paired(&catalog, Some(0), Appearance::Light), Some(1));
        assert_eq!(paired(&catalog[..1], Some(0), Appearance::Light), None);
    }
}
