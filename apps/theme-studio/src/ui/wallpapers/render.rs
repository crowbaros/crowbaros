// SPDX-License-Identifier: MIT

use super::{Generator, Recipe, Studio};
use crowbar_actions::appearance::library::WallpaperStudy;
use crowbar_ui::render_image_from_rgba;
use gpui::{Context, RenderImage, Task, Window};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Frame {
    pub(super) study: WallpaperStudy,
    pub(super) tile: Arc<RenderImage>,
    pub(super) hero: Arc<RenderImage>,
    pub(super) styles: Vec<Arc<RenderImage>>,
}

impl Frame {
    fn render(recipe: Recipe, cancelled: &dyn Fn() -> bool) -> Option<Self> {
        let study = WallpaperStudy::render(recipe, cancelled).ok()?;
        let preview = study.preview();
        let tile = render_image_from_rgba(preview.width, preview.height, preview.rgba.clone())?;
        let image = |recipe: Recipe, width, height| {
            render_image_from_rgba(width, height, recipe.render(width, height, cancelled)?)
        };
        let hero = image(recipe, 960, 540)?;
        let mut styles = Vec::with_capacity(Generator::ALL.len());
        for generator in Generator::ALL {
            let mut sample = recipe;
            sample.settings.generator = generator;
            styles.push(image(sample, 144, 81)?);
        }
        Some(Self {
            study,
            tile,
            hero,
            styles,
        })
    }

    pub(super) fn release(self, w: &mut Window) {
        for image in self.styles.into_iter().chain([self.hero]) {
            let _ = w.drop_image(image);
        }
    }
}

pub(super) struct Work {
    recipe: Recipe,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Work {
    pub(super) fn start(recipe: Recipe, cx: &Context<Studio>) -> (Self, Task<Option<Frame>>) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let work = Self {
            recipe,
            cancelled: cancelled.clone(),
        };
        let task = cx
            .background_executor()
            .spawn(async move { Frame::render(recipe, &|| cancelled.load(Ordering::Relaxed)) });
        (work, task)
    }

    pub(super) fn keep_only(&self, requested: Option<Recipe>) {
        if Some(self.recipe) != requested {
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Action, ArtCommand, init, tests::window};
    use crowbar_theme::ThemeStore;

    #[gpui::test]
    fn edits_cancel_one_worker_and_only_the_last_requested_picture_survives_redraws(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
        cx.update(init);
        let (studio, cx) = window(cx, store.clone(), None);
        cx.simulate_keystrokes("ctrl-n c o v e ctrl-shift-g");
        cx.run_until_parked();
        cx.update(|w, cx| {
            studio.update(cx, |s, cx| {
                let frame = s.art.ready(cx).unwrap();
                assert_eq!(frame.study.recipe().settings.generator, Generator::Landscape);
                assert!(s.art.running.is_none());
                s.execute(Action::Artwork(ArtCommand::NextSeed), w, cx);
                let token = s.art.running.as_ref().unwrap().cancelled.clone();
                assert!(!token.load(Ordering::Relaxed));
                for style in Generator::ALL {
                    s.execute(Action::Artwork(ArtCommand::Style(style)), w, cx);
                    assert!(Arc::ptr_eq(&token, &s.art.running.as_ref().unwrap().cancelled));
                    assert!(token.load(Ordering::Relaxed));
                    assert!(s.art.ready(cx).is_none());
                    s.execute(Action::Artwork(ArtCommand::Use), w, cx);
                    assert!(s.previews.is_empty());
                }
                s.execute(Action::Artwork(ArtCommand::Back), w, cx);
                s.execute(Action::Artwork(ArtCommand::Open), w, cx);
                s.execute(Action::Artwork(ArtCommand::Style(Generator::Gradient)), w, cx);
                assert!(Arc::ptr_eq(&token, &s.art.running.as_ref().unwrap().cancelled));
            });
        });
        cx.run_until_parked();
        let hero = cx.update(|_, cx| {
            let art = &studio.read(cx).art;
            let frame = art.ready(cx).unwrap();
            assert_eq!(frame.study.recipe().settings.generator, Generator::Gradient);
            assert_eq!(frame.study.recipe().settings.seed, 37);
            assert!(art.running.is_none());
            frame.hero.clone()
        });
        for _ in 0..8 {
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let art = &studio.read(cx).art;
                assert!(art.running.is_none());
                assert!(Arc::ptr_eq(&hero, &art.ready(cx).unwrap().hero));
            });
        }
        cx.update(|w, cx| {
            studio.update(cx, |s, cx| {
                s.execute(Action::Artwork(ArtCommand::NextSeed), w, cx);
                let token = s.art.running.as_ref().unwrap().cancelled.clone();
                s.execute(Action::Artwork(ArtCommand::Back), w, cx);
                assert!(token.load(Ordering::Relaxed));
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(!s.art.open() && s.art.running.is_none() && s.previews.is_empty());
        });
        assert!(!store.active_path().exists());
    }
}
