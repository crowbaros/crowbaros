// SPDX-License-Identifier: MIT

mod cache;
#[cfg(test)]
mod tests;

use super::{OriginalArtwork, RenderedWallpaper};
use crate::theme::ThemeCatalog;
use crowbar_theme::{procedural, wallpaper::Fit};
use gpui::{DevicePixels, RenderImage, Size, size};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_TARGETS: usize = 4;
const MAX_LIVE_BYTES: usize = 256 << 20;

pub(crate) fn selected<'a>(
    wallpaper: Option<&'a RenderedWallpaper>,
    catalog: Option<&ThemeCatalog>,
) -> Option<&'a OriginalArtwork> {
    let catalog = catalog?;
    let active = &catalog.active;
    let wallpaper = wallpaper?;
    let art = wallpaper.original.as_ref()?;
    (catalog.original_family.as_ref() == Some(&art.family)
        && active.wallpaper.adjustments.fit == Fit::Fill
        && active.artwork(&wallpaper.info) == Some((art.theme_id.as_str(), art.file.as_str()))
        && procedural::supports(&art.family, &art.file))
    .then_some(art)
}

pub(crate) fn selected_for_lock<'a>(
    own: Option<&'a RenderedWallpaper>,
    desktop: Option<&OriginalArtwork>,
    catalog: Option<&ThemeCatalog>,
) -> Option<&'a OriginalArtwork> {
    let catalog = catalog?;
    let wallpaper = catalog.active.lock_screen.wallpaper.as_ref()?;
    let own = own?;
    let art = own.original.as_ref()?;
    (catalog.lock_original_family.as_ref() == Some(&art.family)
        && wallpaper.setup.adjustments.fit == Fit::Fill
        && wallpaper.artwork(&own.info) == Some((art.theme_id.as_str(), art.file.as_str()))
        && desktop != Some(art)
        && procedural::supports(&art.family, &art.file))
    .then_some(art)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    family: String,
    file: String,
    width: u32,
    height: u32,
}

pub(crate) fn supported_size(pixels: Size<DevicePixels>) -> bool {
    let edge = 1..=procedural::MAX_EDGE as i32;
    edge.contains(&pixels.width.0)
        && edge.contains(&pixels.height.0)
        && pixels.width.0 as u64 * pixels.height.0 as u64 <= procedural::MAX_PIXELS
}

impl Target {
    fn new(art: &OriginalArtwork, pixels: Size<DevicePixels>) -> Option<Self> {
        if !supported_size(pixels) {
            return None;
        }
        Some(Self {
            family: art.family.clone(),
            file: art.file.clone(),
            width: pixels.width.0 as u32,
            height: pixels.height.0 as u32,
        })
    }

    fn size(&self) -> Size<DevicePixels> {
        size(DevicePixels(self.width as i32), DevicePixels(self.height as i32))
    }

    fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

#[derive(Clone)]
pub(crate) struct Job {
    target: Target,
    directory: Option<PathBuf>,
    stop: Arc<AtomicBool>,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(crate) fn draw(&self) -> Option<Arc<RenderImage>> {
        let t = &self.target;
        let cancelled = || self.cancelled();
        let bytes = cache::pixels(self.directory.as_deref(), t, &cancelled, || {
            procedural::render(&t.family, &t.file, t.width, t.height, &cancelled)
        })?;
        crowbar_ui::render_image_from_rgba(t.width, t.height, bytes)
    }
}

#[derive(Default)]
pub(crate) struct Native {
    directory: Option<PathBuf>,
    targets: Vec<Target>,
    running: Option<Job>,
    finished: Vec<(Target, Option<Arc<RenderImage>>)>,
}

impl Native {
    pub(crate) fn new() -> Self {
        Self {
            directory: cache::location(),
            ..Self::default()
        }
    }

    pub(crate) fn sync(
        &mut self,
        art: Option<&OriginalArtwork>,
        sizes: impl IntoIterator<Item = Size<DevicePixels>>,
    ) -> Vec<Arc<RenderImage>> {
        self.targets.clear();
        if let Some(art) = art {
            let mut space = MAX_LIVE_BYTES;
            for pixels in sizes {
                if self.targets.len() == MAX_TARGETS {
                    break;
                }
                let Some(target) = Target::new(art, pixels) else {
                    continue;
                };
                if !self.targets.contains(&target) && target.bytes() <= space {
                    space -= target.bytes();
                    self.targets.push(target);
                }
            }
        }

        if let Some(job) = &self.running
            && !self.targets.contains(&job.target)
        {
            job.stop.store(true, Ordering::Relaxed);
        }
        self.finished
            .extract_if(.., |(target, _)| !self.targets.contains(target))
            .filter_map(|(_, image)| image)
            .collect()
    }

    pub(crate) fn busy(&self) -> bool {
        self.running.is_some()
    }

    pub(crate) fn start(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        let target = self
            .targets
            .iter()
            .find(|target| !self.finished.iter().any(|(done, _)| done == *target))?;
        let job = Job {
            target: target.clone(),
            directory: self.directory.clone(),
            stop: Arc::new(AtomicBool::new(false)),
        };
        self.running = Some(job.clone());
        Some(job)
    }

    pub(crate) fn finish(&mut self, image: Option<Arc<RenderImage>>) -> Option<Size<DevicePixels>> {
        let job = self.running.take()?;
        if job.cancelled() || !self.targets.contains(&job.target) {
            return None;
        }
        let size = job.target.size();
        let image = image.filter(|image| image.size(0) == size);
        let ready = image.as_ref().map(|_| size);
        self.finished.push((job.target, image));
        ready
    }

    pub(crate) fn image(&self, size: Size<DevicePixels>) -> Option<Arc<RenderImage>> {
        self.finished
            .iter()
            .find(|(target, _)| target.size() == size)?
            .1
            .clone()
    }
}
