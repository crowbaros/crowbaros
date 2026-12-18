// SPDX-License-Identifier: MIT

use super::{AppearanceState, ReadState, Settings, Wallpaper, appearance, catalog};
use crowbar_theme::Theme as Design;
use gpui::{Context, RenderImage, Window};
use std::{ops::Range, sync::Arc};

#[derive(Clone, PartialEq, Eq)]
enum Source {
    Saved(String),
    Personal(appearance::PersonalPicture),
    Builtin(Wallpaper),
    Catalog(Box<Design>, String),
}

impl Source {
    fn catalog(design: &Design, name: &str) -> Self {
        if catalog::preset(design).is_some()
            && let Some(choice) = Wallpaper::ALL.into_iter().find(|w| w.background_filename() == name)
        {
            return Self::Builtin(choice);
        }
        Self::Catalog(Box::new(design.clone()), name.into())
    }

    fn desktop(state: &AppearanceState) -> Option<Self> {
        let latest = state.latest_revision()?;
        if let Some(photo) = state.pending_photo() {
            return Some(match photo {
                appearance::PhotoEdit::Pin(picture) => Self::Personal(picture.clone()),
                appearance::PhotoEdit::FollowBuiltin(_) | appearance::PhotoEdit::FollowSelection => {
                    Self::Builtin(latest.preferences().wallpaper)
                }
                appearance::PhotoEdit::FollowTheme { theme, background, .. } => Self::catalog(theme, background),
            });
        }
        if state.photo_lock() {
            return Some(Self::Saved(latest.choice().wallpaper_info()?.revision.clone()));
        }
        if let Some(draft) = &state.catalog_draft {
            if let Some(name) = &draft.background {
                return Some(Self::catalog(&draft.theme, name));
            }
            return Some(Self::Builtin(latest.preferences().wallpaper));
        }
        if !state.selection.wallpaper
            && let Some(info) = latest.choice().wallpaper_info()
        {
            return Some(Self::Saved(info.revision.clone()));
        }
        Some(Self::Builtin(state.displayed().wallpaper))
    }

    fn gallery(state: &AppearanceState, design: &Design) -> Option<Self> {
        if state.chosen_design() == Some(design) && !state.photo_lock() {
            return Self::desktop(state);
        }
        let name = state
            .latest_revision()
            .and_then(|saved| saved.choice().background_for(design))
            .or_else(|| design.backgrounds.first().map(String::as_str))?;
        Some(Self::catalog(design, name))
    }

    fn load(
        &self,
        paths: &appearance::AppearancePaths,
        revision: &appearance::AppearanceRevision,
    ) -> Option<Thumbnail> {
        let data = match self {
            Self::Saved(_) => appearance::preview_wallpaper(paths, revision, None),
            Self::Personal(picture) => picture.preview(),
            Self::Builtin(choice) => appearance::preview_wallpaper(paths, revision, Some(*choice)),
            Self::Catalog(design, name) => appearance::preview_background(paths, design, name),
        }
        .ok()?;
        Some(Thumbnail {
            image: crowbar_ui::render_image_from_rgba(data.width, data.height, data.rgba)?,
            digest: data.digest,
        })
    }
}

pub(super) struct Thumbnail {
    pub(super) image: Arc<RenderImage>,
    digest: [u8; 32],
}

#[derive(Default)]
pub(super) struct Pictures {
    pub(super) design: Option<Design>,
    desktop: Option<Source>,
    visible: Vec<Source>,
    themes: Vec<Option<Source>>,
    loaded: Vec<(Source, Option<Thumbnail>)>,
    epoch: u64,
    stale: bool,
    busy: bool,
}

impl Pictures {
    pub(super) fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.stale = true;
    }

    fn lookup(&self, source: &Source) -> Option<&Option<Thumbnail>> {
        self.loaded.iter().find(|(key, _)| key == source).map(|(_, tile)| tile)
    }

    pub(super) fn tile(&self, slot: usize) -> Option<&Option<Thumbnail>> {
        self.lookup(self.visible.get(slot)?)
    }

    pub(super) fn theme(&self, slot: usize) -> Option<&Thumbnail> {
        self.lookup(self.themes.get(slot)?.as_ref()?)?.as_ref()
    }

    pub(super) fn digest(&self, slot: usize) -> Option<[u8; 32]> {
        self.tile(slot)?.as_ref().map(|tile| tile.digest)
    }

    pub(super) fn desktop(&self) -> Option<&Option<Thumbnail>> {
        self.lookup(self.desktop.as_ref()?)
    }

    pub(super) fn prepare(
        &mut self,
        state: &mut AppearanceState,
        range: Range<usize>,
        designs: &[usize],
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let design = state.chosen_design();
        if self.design.as_ref() != design {
            self.design = design.cloned();
        }
        let show = state.read == ReadState::Ready && !state.displayed().studio;
        let desktop = if show { Source::desktop(state) } else { None };
        let mut visible = Vec::new();
        if show && let Some(theme) = design {
            for name in theme.backgrounds.iter().take(range.end).skip(range.start) {
                visible.push(Source::catalog(theme, name));
            }
        }
        let themes: Vec<_> = if show {
            designs
                .iter()
                .map(|&i| Source::gallery(state, &state.catalog[i]))
                .collect()
        } else {
            Vec::new()
        };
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
                if let Some(tile) = tile {
                    let _ = window.drop_image(tile.image.clone());
                }
                false
            });
            self.desktop = desktop;
            self.visible = visible;
            self.themes = themes;
            self.stale = false;
        }
        if let Some(Source::Catalog(_, name)) = &self.desktop
            && let Some(draft) = &mut state.catalog_draft
            && draft.background.as_ref() == Some(name)
            && draft.digest.is_none()
        {
            draft.digest = self
                .desktop()
                .and_then(|picture| picture.as_ref())
                .map(|tile| tile.digest);
        }
        if self.busy {
            return;
        }
        let Some(source) = self
            .desktop
            .iter()
            .chain(&self.visible)
            .chain(self.themes.iter().flatten())
            .find(|source| self.lookup(source).is_none())
            .cloned()
        else {
            return;
        };
        let Some(revision) = state.latest_revision().cloned() else {
            return;
        };
        self.busy = true;
        let epoch = self.epoch;
        let paths = state.paths.clone();
        let task = cx.background_executor().spawn(async move {
            let tile = source.load(&paths, &revision);
            (source, tile)
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                let current = &mut this.pages.appearance.pictures;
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
    fn the_desktop_uses_saved_pixels_until_the_person_chooses_a_different_picture() {
        let dir = tempfile::tempdir().unwrap();
        let paths = appearance::AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("themes"));
        let harbor = crate::tree_tests::add_harbor(&paths);
        appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
        let file = paths
            .theme_store()
            .resolve_background_path(&harbor, Some("harbor-west.png"))
            .unwrap();
        image::RgbaImage::from_pixel(3, 2, image::Rgba([14_u8, 45, 76, 255]))
            .save(file)
            .unwrap();
        let mut state = AppearanceState::load(paths);
        let check = |state: &AppearanceState, bgra: [u8; 4]| {
            let tile = Source::desktop(state)
                .unwrap()
                .load(&state.paths, state.latest_revision().unwrap())
                .unwrap();
            assert_eq!(tile.image.as_bytes(0).unwrap(), bgra.repeat(6));
        };
        check(&state, [130, 90, 191, 255]);
        assert!(state.choose_picture(0, None));
        check(&state, [130, 90, 75, 255]);
        assert!(state.choose_picture(1, None));
        check(&state, [76, 45, 14, 255]);
        assert!(state.undo());
        check(&state, [130, 90, 191, 255]);
    }
}
