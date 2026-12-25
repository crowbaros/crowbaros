// SPDX-License-Identifier: MIT

use crate::{Settings, pages::appearance::state::PictureFile};
use crowbar_actions::appearance::{
    AppearancePaths,
    thumbnails::{ThumbnailQueue, ThumbnailRequest, ThumbnailSize},
};
use gpui::{Context, Img, RenderImage, Window, img, prelude::*};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

const FADE: Duration = Duration::from_millis(160);

type Tile = Option<Arc<RenderImage>>;

struct Loaded {
    file: PictureFile,
    image: Tile,
    arrived: Option<Instant>,
}

pub(super) struct Pictures {
    queue: Option<ThumbnailQueue<Tile>>,
    loaded: HashMap<ThumbnailRequest, Loaded>,
    wanted: Vec<(PictureFile, ThumbnailSize)>,
    motion: bool,
}

fn request(file: &PictureFile, size: ThumbnailSize) -> ThumbnailRequest {
    ThumbnailRequest {
        file: file.path.clone(),
        size,
    }
}

impl Pictures {
    pub(super) fn new(paths: Option<&AppearancePaths>, cx: &mut Context<Settings>) -> Self {
        let queue = paths.map(|paths| {
            let (queue, mut arrivals) = paths.thumbnails().queue(|picture| {
                let picture = picture.ok()?;
                crowbar_ui::render_image_from_rgba(picture.width, picture.height, picture.rgba)
            });
            cx.spawn(async move |this, cx| {
                while let Some((request, image)) = arrivals.next().await {
                    let updated = this.update(cx, |this, cx| {
                        this.pages.appearance.themes.pictures.arrive(request, image, cx);
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            })
            .detach();
            queue
        });
        Self {
            queue,
            loaded: HashMap::new(),
            wanted: Vec::new(),
            motion: false,
        }
    }

    fn arrive(&mut self, request: ThumbnailRequest, image: Tile, cx: &mut Context<Settings>) {
        let Some((file, _)) = self
            .wanted
            .iter()
            .find(|(file, size)| *size == request.size && file.path == request.file)
        else {
            return;
        };
        let loaded = Loaded {
            file: file.clone(),
            image,
            arrived: (!self.loaded.contains_key(&request)).then(Instant::now),
        };
        if let Some(old) = self.loaded.insert(request, loaded).and_then(|old| old.image) {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    pub(super) fn keep(&mut self, shown: &PictureFile, next: &PictureFile) {
        for size in [ThumbnailSize::Standard, ThumbnailSize::Dense] {
            let next = request(next, size);
            if !self.loaded.contains_key(&next)
                && let Some(picture) = self.loaded.remove(&request(shown, size))
            {
                self.loaded.insert(next, picture);
            }
        }
    }

    pub(super) fn show(&mut self, wanted: Vec<(PictureFile, ThumbnailSize)>, motion: bool, window: &mut Window) {
        self.motion = motion;
        if motion && self.loaded.values().any(|picture| picture.opacity() < 1.) {
            window.request_animation_frame();
        }
        if wanted == self.wanted {
            return;
        }
        let replaced = |(file, size): &(PictureFile, ThumbnailSize)| {
            wanted
                .iter()
                .any(|(next, next_size)| size == next_size && file.path == next.path && file.stamp != next.stamp)
        };
        let restart = self.wanted.iter().any(replaced);
        self.loaded.retain(|request, picture| {
            let kept = wanted
                .iter()
                .any(|(file, size)| *size == request.size && file.path == request.file);
            if !kept && let Some(image) = picture.image.take() {
                let _ = window.drop_image(image);
            }
            kept
        });
        if let Some(queue) = &self.queue {
            if restart {
                queue.restart();
            }
            queue.show(wanted.iter().filter_map(|(file, size)| {
                let request = request(file, *size);
                let current = self.loaded.get(&request).is_some_and(|picture| picture.file == *file);
                (!current).then_some(request)
            }));
        }
        self.wanted = wanted;
    }

    fn loaded(&self, file: &PictureFile, size: ThumbnailSize) -> Option<&Loaded> {
        self.loaded.get(&request(file, size))
    }

    pub(super) fn image(&self, file: &PictureFile, size: ThumbnailSize) -> Option<Img> {
        let other = match size {
            ThumbnailSize::Standard => ThumbnailSize::Dense,
            ThumbnailSize::Dense => ThumbnailSize::Standard,
        };
        let exact = self.loaded(file, size);
        let standin = self.loaded(file, other).filter(|picture| picture.image.is_some());
        let settled = |picture: &&Loaded| !self.motion || picture.opacity() >= 1.;
        let shown = exact.filter(settled).or(standin).or(exact)?;
        let opacity = if self.motion { shown.opacity() } else { 1. };
        shown.image.clone().map(|image| img(image).opacity(opacity))
    }

    pub(super) fn render_image(&self, file: &PictureFile) -> Tile {
        [ThumbnailSize::Dense, ThumbnailSize::Standard]
            .into_iter()
            .find_map(|size| self.loaded(file, size)?.image.clone())
    }

    pub(super) fn missing(&self, file: &PictureFile, size: ThumbnailSize) -> bool {
        self.loaded(file, size).is_some_and(|picture| picture.image.is_none())
    }
}

impl Loaded {
    fn opacity(&self) -> f32 {
        let Some(arrived) = self.arrived else { return 1. };
        let left = 1. - (arrived.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.);
        1. - left * left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree_tests::tests::fake_backends;
    use crowbar_actions::appearance::{self, PersonalPicture};
    use gpui::TestAppContext;

    #[gpui::test]
    async fn a_picture_of_ones_own_stays_on_show_while_it_is_saved(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        backends.draw_pictures = true;
        let paths = paths.with_cache_dir(dir.path().join("cache"));
        let picture = dir.path().join("own.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 40, 75, 255]))
            .save(&picture)
            .unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
        cx.condition(&view, |this, _| this.pages.appearance.desktop_picture().is_some())
            .await;
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                let state = &mut this.pages.appearance.state;
                let read = PersonalPicture::read(&picture).unwrap();
                let opening = state.open_picture();
                state.picture_opened(opening, Ok((read, PictureFile::read(picture.clone()))));
                cx.notify();
            });
        });
        let own = |this: &Settings| {
            let shown = this.pages.appearance.desktop_picture();
            shown.is_some_and(|image| image.as_bytes(0).unwrap().starts_with(&[75, 40, 1, 255]))
        };
        cx.condition(&view, move |this, _| own(this)).await;
        cx.update(|_, cx| view.update(cx, |this, cx| this.pages.appearance.send(cx)));
        let mut flashed = false;
        cx.condition(&view, |this, _| {
            flashed |= !own(this);
            !this.pages.appearance.state.sending()
        })
        .await;
        assert!(!flashed);
        assert!(appearance::get(&paths).unwrap().wallpaper_pinned);
        cx.run_until_parked();
        cx.read(|cx| assert!(own(view.read(cx))));
    }
}
