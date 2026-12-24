// SPDX-License-Identifier: MIT

use super::{AppearanceState, Picture};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearancePaths, AppearanceRevision, PersonalPicture};
use crowbar_theme::Theme;
use gpui::{Context, RenderImage, Window};
use std::{ops::Range, sync::Arc};

#[derive(Clone, PartialEq, Eq)]
enum Source {
    Saved(String),
    Builtin,
    Personal(PersonalPicture),
    Theme(Box<Theme>, String),
}

impl Source {
    fn desktop(state: &AppearanceState) -> Self {
        match state.picture() {
            Picture::Saved => Self::Saved(state.saved().wallpaper_info().map_or_else(
                || state.saved().builtin_wallpaper().slug().into(),
                |info| info.revision.clone(),
            )),
            Picture::Builtin => Self::Builtin,
            Picture::Personal(picture) => Self::Personal(picture.clone()),
            Picture::Theme(theme, name) => Self::theme(theme, name),
        }
    }

    fn theme(theme: &Theme, name: &str) -> Self {
        Self::Theme(Box::new(theme.clone()), name.into())
    }

    fn card(state: &AppearanceState, theme: &Theme) -> Option<Self> {
        if state.theme() == Some(theme) && !state.pinned() {
            return Some(Self::desktop(state));
        }
        Some(Self::theme(theme, state.background_for(theme)?))
    }

    fn load(&self, paths: &AppearancePaths, saved: &AppearanceRevision) -> Tile {
        let data = match self {
            Self::Saved(_) => appearance::preview_wallpaper(paths, saved, None),
            Self::Builtin => appearance::preview_wallpaper(paths, saved, Some(saved.choice().builtin_wallpaper())),
            Self::Personal(picture) => picture.preview(),
            Self::Theme(theme, name) => appearance::preview_background(paths, theme, name),
        }
        .ok()?;
        crowbar_ui::render_image_from_rgba(data.width, data.height, data.rgba)
    }
}

type Tile = Option<Arc<RenderImage>>;

#[derive(Default)]
pub(super) struct Pictures {
    desktop: Option<Source>,
    visible: Vec<Source>,
    themes: Vec<Option<Source>>,
    loaded: Vec<(Source, Tile)>,
    epoch: u64,
    stale: bool,
    busy: bool,
}

impl Pictures {
    pub(super) fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.stale = true;
    }

    fn lookup(&self, source: &Source) -> Option<&Tile> {
        self.loaded.iter().find(|(key, _)| key == source).map(|(_, tile)| tile)
    }

    pub(super) fn tile(&self, slot: usize) -> Option<&Tile> {
        self.lookup(self.visible.get(slot)?)
    }

    pub(super) fn theme(&self, slot: usize) -> Tile {
        self.lookup(self.themes.get(slot)?.as_ref()?)?.clone()
    }

    pub(super) fn desktop(&self) -> Option<&Tile> {
        self.lookup(self.desktop.as_ref()?)
    }

    pub(super) fn prepare<'a>(
        &mut self,
        state: &AppearanceState,
        paths: &AppearancePaths,
        (wallpapers, cards): (Range<usize>, impl Iterator<Item = &'a Theme>),
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let (mut desktop, mut visible, mut themes) = (None, Vec::new(), Vec::new());
        if state.ready() {
            desktop = Some(Source::desktop(state));
            if let Some(theme) = state.theme() {
                let names = theme.backgrounds.iter().take(wallpapers.end).skip(wallpapers.start);
                visible = names.map(|name| Source::theme(theme, name)).collect();
            }
            themes = cards.map(|theme| Source::card(state, theme)).collect();
        }
        if self.stale || desktop != self.desktop || visible != self.visible || themes != self.themes {
            self.epoch = self.epoch.wrapping_add(1);
            self.loaded.retain(|(source, tile)| {
                if !self.stale
                    && (Some(source) == desktop.as_ref()
                        || visible.contains(source)
                        || themes.iter().flatten().any(|s| s == source))
                {
                    return true;
                }
                if let Some(image) = tile {
                    let _ = window.drop_image(image.clone());
                }
                false
            });
            self.desktop = desktop;
            self.visible = visible;
            self.themes = themes;
            self.stale = false;
        }
        if self.busy {
            return;
        }
        let wanted = self
            .desktop
            .iter()
            .chain(&self.visible)
            .chain(self.themes.iter().flatten())
            .find(|source| self.lookup(source).is_none());
        let (Some(source), Some(saved)) = (wanted.cloned(), state.latest().cloned()) else {
            return;
        };
        self.busy = true;
        let epoch = self.epoch;
        let paths = paths.clone();
        let task = cx.background_executor().spawn(async move {
            let tile = source.load(&paths, &saved);
            (source, tile)
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                let current = &mut this.pages.appearance.themes.pictures;
                current.busy = false;
                if current.epoch == epoch {
                    current.loaded.push(loaded);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_background_decodes_to_a_bounded_preview() {
        let dir = tempfile::tempdir().unwrap();
        let paths = appearance::AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("themes"));
        let store = paths.theme_store();
        let mut seen = std::collections::BTreeSet::new();
        for design in crowbar_theme::builtin_themes() {
            for name in &design.backgrounds {
                let path = store
                    .resolve_background_path(&design, Some(name))
                    .unwrap_or_else(|| panic!("missing {name}"));
                if seen.insert(path) {
                    let picture = appearance::preview_background(&paths, &design, name)
                        .unwrap_or_else(|error| panic!("{name}: {error}"));
                    assert!((1..=384).contains(&picture.width), "{name}");
                    assert!((1..=216).contains(&picture.height), "{name}");
                    assert_eq!(picture.rgba.len(), (picture.width * picture.height * 4) as usize);
                }
            }
        }
    }

    #[test]
    fn the_sample_shows_saved_pixels_until_the_person_chooses_another_picture() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::tree_tests::tests::window_paths(&dir, "config");
        let harbor = crate::tree_tests::add_harbor(&paths);
        let change = appearance::AppearanceChange {
            theme: Some(harbor.id.clone()),
            wallpaper: Some(appearance::WallpaperChange::Background("harbor-west.png".into())),
            ..Default::default()
        };
        appearance::apply(&paths, &change).unwrap();
        let file = paths
            .theme_store()
            .resolve_background_path(&harbor, Some("harbor-west.png"))
            .unwrap();
        image::RgbaImage::from_pixel(3, 2, image::Rgba([14_u8, 45, 76, 255]))
            .save(file)
            .unwrap();
        let mut state = AppearanceState::new();
        state.observe(crate::pages::appearance::load(&paths));
        let check = |state: &AppearanceState, bgra: [u8; 4]| {
            let tile = Source::desktop(state).load(&paths, state.latest().unwrap()).unwrap();
            assert_eq!(tile.as_bytes(0).unwrap(), bgra.repeat(6));
        };
        check(&state, [130, 90, 191, 255]);
        assert!(state.choose_background(0));
        check(&state, [130, 90, 75, 255]);
        state.discard();
        check(&state, [130, 90, 191, 255]);
    }
}
