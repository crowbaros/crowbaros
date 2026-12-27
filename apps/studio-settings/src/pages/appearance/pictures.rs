// SPDX-License-Identifier: MIT
//! The small pictures both pages draw, made on workers and released when nothing shows them.

use super::state::PictureFile;
use crate::Settings;
use crowbar_actions::appearance::{
    AppearancePaths,
    thumbnails::{ThumbnailQueue, ThumbnailRequest, ThumbnailSize},
    wallpaper_size,
};
use gpui::{Context, Img, RenderImage, Task, Window, img, prelude::*};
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

struct Measured {
    size: Option<(u32, u32)>,
    _reading: Task<()>,
}

pub(in crate::pages) struct Shown {
    pub(in crate::pages) image: Arc<RenderImage>,
    pub(in crate::pages) opacity: f32,
}

impl Shown {
    pub(in crate::pages) fn pixels(&self) -> (u32, u32) {
        let size = self.image.size(0);
        (size.width.0 as u32, size.height.0 as u32)
    }
}

pub(in crate::pages) struct Pictures {
    queue: Option<ThumbnailQueue<Tile>>,
    loaded: HashMap<ThumbnailRequest, Loaded>,
    wanted: Vec<(PictureFile, ThumbnailSize)>,
    measured: HashMap<PictureFile, Measured>,
    motion: bool,
}

fn request(file: &PictureFile, size: ThumbnailSize) -> ThumbnailRequest {
    ThumbnailRequest {
        file: file.path.clone(),
        size,
    }
}

fn other_size(size: ThumbnailSize) -> ThumbnailSize {
    match size {
        ThumbnailSize::Standard => ThumbnailSize::Dense,
        ThumbnailSize::Dense => ThumbnailSize::Standard,
    }
}

impl Pictures {
    pub(in crate::pages) fn new(paths: Option<&AppearancePaths>, cx: &mut Context<Settings>) -> Self {
        let queue = paths.map(|paths| {
            let (queue, mut arrivals) = paths.thumbnails().queue(|picture| {
                let picture = picture.ok()?;
                crowbar_ui::render_wallpaper(picture.width, picture.height, picture.rgba)
            });
            cx.spawn(async move |this, cx| {
                while let Some((request, image)) = arrivals.next().await {
                    let updated = this.update(cx, |this, cx| {
                        this.pages.wallpapers.appearance.pictures.arrive(request, image, cx);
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
            measured: HashMap::new(),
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
        let replaces = self.loaded.contains_key(&request) || self.standin(file, request.size).is_some();
        let loaded = Loaded {
            file: file.clone(),
            image,
            arrived: (!replaces).then(Instant::now),
        };
        let other = ThumbnailRequest {
            size: other_size(request.size),
            ..request.clone()
        };
        let other_wanted = self
            .wanted
            .iter()
            .any(|(file, size)| *size == other.size && file.path == other.file);
        let replaced = self.loaded.insert(request, loaded);
        let outgrown = (!other_wanted).then(|| self.loaded.remove(&other)).flatten();
        for old in [replaced, outgrown].into_iter().flatten() {
            if let Some(image) = old.image {
                cx.drop_image(image, None);
            }
        }
        cx.notify();
    }

    pub(in crate::pages) fn measure(&mut self, files: Vec<PictureFile>, cx: &Context<Settings>) {
        if self.queue.is_none() {
            return;
        }
        self.measured.retain(|file, _| files.contains(file));
        for file in files {
            if self.measured.contains_key(&file) {
                continue;
            }
            let path = file.path.clone();
            let read = cx.background_executor().spawn(async move { wallpaper_size(&path) });
            let asked = file.clone();
            let _reading = cx.spawn(async move |this, cx| {
                let size = read.await;
                let _ = this.update(cx, |this, cx| {
                    let measured = &mut this.pages.wallpapers.appearance.pictures.measured;
                    if let Some(measured) = measured.get_mut(&asked) {
                        measured.size = size;
                        cx.notify();
                    }
                });
            });
            self.measured.insert(file, Measured { size: None, _reading });
        }
    }

    pub(in crate::pages) fn own_size(&self, file: &PictureFile) -> Option<(u32, u32)> {
        self.measured.get(file)?.size
    }

    pub(in crate::pages) fn show(
        &mut self,
        wanted: Vec<(PictureFile, ThumbnailSize)>,
        motion: bool,
        window: &mut Window,
    ) {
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
        let awaited: Vec<_> = wanted
            .iter()
            .filter(|(file, size)| self.loaded(file, *size).is_none())
            .map(|(file, _)| file.path.clone())
            .collect();
        self.loaded.retain(|request, picture| {
            let kept = awaited.contains(&request.file)
                || wanted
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

    #[cfg(test)]
    pub(super) fn holds_only_what_is_on_show(&self) -> bool {
        self.loaded.keys().all(|held| {
            let mut files = self.wanted.iter().filter(|(file, _)| file.path == held.file);
            files.any(|(file, size)| *size == held.size || self.loaded(file, *size).is_none())
        })
    }

    fn standin(&self, file: &PictureFile, size: ThumbnailSize) -> Option<&Loaded> {
        self.loaded(file, other_size(size))
            .filter(|picture| picture.image.is_some())
    }

    fn loaded(&self, file: &PictureFile, size: ThumbnailSize) -> Option<&Loaded> {
        self.loaded.get(&request(file, size))
    }

    pub(in crate::pages) fn image(&self, file: &PictureFile, size: ThumbnailSize) -> Option<Img> {
        self.shown(file, size)
            .map(|shown| img(shown.image).opacity(shown.opacity))
    }

    pub(in crate::pages) fn shown(&self, file: &PictureFile, size: ThumbnailSize) -> Option<Shown> {
        let exact = self.loaded(file, size);
        let standin = self.standin(file, size);
        let settled = |picture: &&Loaded| !self.motion || picture.opacity() >= 1.;
        let shown = exact.filter(settled).or(standin).or(exact)?;
        let opacity = if self.motion { shown.opacity() } else { 1. };
        shown.image.clone().map(|image| Shown { image, opacity })
    }

    pub(in crate::pages) fn missing(&self, file: &PictureFile, size: ThumbnailSize) -> bool {
        self.loaded(file, size)
            .or_else(|| self.loaded(file, other_size(size)))
            .is_some_and(|picture| picture.image.is_none())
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
    use crowbar_actions::appearance::{self, WallpaperAddArgs};
    use gpui::TestAppContext;

    #[gpui::test]
    async fn a_chosen_picture_stays_on_show_while_it_is_saved(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        backends.draw_pictures = true;
        let paths = paths.with_cache_dir(dir.path().join("cache"));
        let path = dir.path().join("own.png");
        image::RgbaImage::from_pixel(32, 18, image::Rgba([1, 40, 75, 255]))
            .save(&path)
            .unwrap();
        let args = WallpaperAddArgs { path, generated: false };
        let own = appearance::add_wallpaper(&paths, &args).unwrap();
        let page = crate::pages::PageId::Wallpapers;
        let (view, cx) =
            cx.add_window_view(|window, cx| Settings::new_at_page(paths.clone(), backends, page, window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
        cx.condition(&view, |this, _| {
            this.pages.wallpapers.appearance.state.listed(&own).is_some()
        })
        .await;
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers.appearance;
                assert!(
                    page.state
                        .choose_wallpaper(&super::super::state::Choice::Picture(own.clone()))
                );
                cx.notify();
            });
        });
        let shows = |this: &Settings| {
            let shown = this.pages.wallpapers.appearance.settled_picture();
            shown.is_some_and(|image| image.as_bytes(0).unwrap().starts_with(&[75, 40, 1, 255]))
        };
        cx.condition(&view, move |this, _| shows(this)).await;
        cx.update(|_, cx| view.update(cx, |this, cx| this.pages.wallpapers.appearance.send(cx)));
        let mut flashed = false;
        cx.condition(&view, |this, _| {
            flashed |= !shows(this);
            !this.pages.wallpapers.appearance.state.sending()
        })
        .await;
        cx.run_until_parked();
        cx.read(|cx| assert!(shows(view.read(cx)) && !flashed));
        assert_eq!(appearance::get(&paths).unwrap().wallpaper_choice, Some(own.to_string()));
    }
}
