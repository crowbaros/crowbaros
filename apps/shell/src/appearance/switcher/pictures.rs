// SPDX-License-Identifier: MIT

use super::ThemeSwitcher;
use crate::launcher_client::switcher::{PictureKey, Thumbnail};
use gpui::{Context, RenderImage, Window};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Pictures {
    pub saved: Option<Arc<RenderImage>>,
    visible: Vec<PictureKey>,
    loaded: Vec<(PictureKey, Option<Thumbnail>)>,
    epoch: u64,
    busy: bool,
}

impl Pictures {
    pub(super) fn clear(&mut self, w: &mut Window) {
        self.retain(Vec::new(), w);
        if let Some(image) = self.saved.take() {
            let _ = w.drop_image(image);
        }
    }

    fn lookup(&self, key: &PictureKey) -> Option<&Option<Thumbnail>> {
        self.loaded.iter().find(|(k, _)| k == key).map(|(_, tile)| tile)
    }

    pub(super) fn get(&self, key: &PictureKey) -> Option<&Thumbnail> {
        self.lookup(key)?.as_ref()
    }

    pub(super) fn failed(&self, key: &PictureKey) -> bool {
        self.lookup(key).is_some_and(Option::is_none)
    }

    pub(super) fn retain(&mut self, visible: Vec<PictureKey>, w: &mut Window) {
        if self.visible == visible {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.loaded.retain(|(key, tile)| {
            if visible.contains(key) {
                return true;
            }
            if let Some(tile) = tile {
                let _ = w.drop_image(tile.image.clone());
            }
            false
        });
        self.visible = visible;
    }

    pub(super) fn load(&mut self, client: super::LauncherClient, cx: &mut Context<ThemeSwitcher>) {
        if self.busy {
            return;
        }
        let Some(key) = self.visible.iter().find(|key| self.lookup(key).is_none()).cloned() else {
            return;
        };
        self.busy = true;
        let epoch = self.epoch;
        let work = cx.background_executor().spawn(async move {
            let tile = client.theme_thumbnail(&key).ok();
            (key, tile)
        });
        cx.spawn(async move |view, cx| {
            let loaded = work.await;
            let _ = view.update(cx, |this, cx| {
                this.pictures.busy = false;
                if this.pictures.epoch == epoch {
                    this.pictures.loaded.push(loaded);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
