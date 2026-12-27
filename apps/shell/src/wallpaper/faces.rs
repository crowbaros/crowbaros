// SPDX-License-Identifier: MIT
//! The lock screen of each display, kept ready so that it opens with the right ink.

use crate::theme::Wallpaper;
use crowbar_theme::style::SurfaceStyle;
use crowbar_ui::{
    SampleWallpaper, UiPalette,
    lock_screen::{Face, Geometry},
};
use gpui::RenderImage;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Wanted {
    pub(crate) geometry: Geometry,
    pub(crate) palette: UiPalette,
    pub(crate) style: SurfaceStyle,
    pub(crate) wallpaper: SampleWallpaper,
}

impl Wanted {
    pub(crate) fn face(self) -> Face {
        Face::new(self.geometry, self.palette, self.style, self.wallpaper)
    }

    fn is(&self, face: &Face) -> bool {
        self.geometry == face.geometry
            && self.palette == face.palette
            && self.style == face.style
            && self.wallpaper == face.wallpaper
    }
}

fn near(one: (f32, f32), other: (f32, f32)) -> bool {
    (one.0 - other.0).abs() <= 1. && (one.1 - other.1).abs() <= 1.
}

#[derive(Default)]
pub(crate) struct Faces {
    wanted: Vec<Wanted>,
    ready: Vec<Face>,
    running: bool,
    waiting: Option<Wallpaper>,
}

impl Faces {
    pub(crate) fn want(&mut self, wanted: Vec<Wanted>) {
        self.waiting = None;
        self.wanted.clear();
        for next in wanted {
            let display = next.geometry.display;
            if !self.wanted.iter().any(|kept| near(kept.geometry.display, display)) {
                self.wanted.push(next);
            }
        }
        let wanted = &self.wanted;
        self.ready.retain(|face| {
            wanted
                .iter()
                .any(|kept| near(kept.geometry.display, face.geometry.display))
        });
    }

    pub(crate) fn wait_for(&mut self, artwork: Wallpaper) {
        self.waiting = Some(artwork);
    }

    pub(crate) fn waiting(&self) -> Option<Wallpaper> {
        self.waiting
    }

    pub(crate) fn start(&mut self) -> Option<Wanted> {
        if self.running {
            return None;
        }
        let next = self
            .wanted
            .iter()
            .find(|wanted| !self.ready.iter().any(|face| wanted.is(face)))?
            .clone();
        self.running = true;
        Some(next)
    }

    pub(crate) fn finish(&mut self, face: Face) -> Vec<Arc<RenderImage>> {
        self.running = false;
        if !self.wanted.iter().any(|wanted| wanted.is(&face)) {
            return Vec::new();
        }
        let display = face.geometry.display;
        let gone: Vec<_> = self
            .ready
            .extract_if(.., |old| near(old.geometry.display, display))
            .collect();
        self.ready.push(face);
        gone.iter()
            .flat_map(Self::images)
            .filter(|image| !self.ready.iter().flat_map(Self::images).any(|kept| kept.id == image.id))
            .cloned()
            .collect()
    }

    fn images(face: &Face) -> impl Iterator<Item = &Arc<RenderImage>> {
        let picture = face.wallpaper.image.as_ref().map(|(image, _)| image);
        picture.into_iter().chain(face.backing.image())
    }

    pub(crate) fn face(&self, display: (f32, f32)) -> Option<&Face> {
        self.ready.iter().find(|face| near(face.geometry.display, display))
    }
}
