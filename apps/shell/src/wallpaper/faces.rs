// SPDX-License-Identifier: MIT

use crate::theme::Wallpaper;
use crowbar_theme::style::SurfaceStyle;
use crowbar_ui::{
    SampleWallpaper, UiPalette,
    lock_screen::{Face, Geometry},
};
use gpui::{DevicePixels, DisplayId, Pixels, RenderImage, Size};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Screen {
    pub(crate) logical: (f32, f32),
    pub(crate) physical: Size<DevicePixels>,
}

impl Screen {
    pub(crate) fn new(logical: Size<Pixels>, physical: Size<DevicePixels>) -> Option<Self> {
        let logical = (f32::from(logical.width).round(), f32::from(logical.height).round());
        (logical.0 >= 1. && logical.1 >= 1. && physical.width.0 > 0).then_some(Self { logical, physical })
    }
}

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

    fn fits(&self, geometry: &Geometry, wallpaper: &SampleWallpaper) -> bool {
        near(self.geometry.display, geometry.display) && self.wallpaper.display == wallpaper.display
    }

    fn fits_face(&self, face: &Face) -> bool {
        self.fits(&face.geometry, &face.wallpaper)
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
    screens: HashMap<DisplayId, Screen>,
    wanted: Vec<Wanted>,
    ready: Vec<Face>,
    running: bool,
    waiting: Option<Wallpaper>,
}

impl Faces {
    pub(crate) fn measure(&mut self, display: DisplayId, screen: Screen) -> bool {
        self.screens.insert(display, screen) != Some(screen)
    }

    pub(crate) fn screen(&self, display: DisplayId) -> Option<Screen> {
        self.screens.get(&display).copied()
    }

    pub(crate) fn want(&mut self, wanted: Vec<Wanted>) {
        self.waiting = None;
        self.wanted.clear();
        for next in wanted {
            if !self
                .wanted
                .iter()
                .any(|kept| kept.fits(&next.geometry, &next.wallpaper))
            {
                self.wanted.push(next);
            }
        }
        let wanted = &self.wanted;
        self.ready.retain(|face| wanted.iter().any(|kept| kept.fits_face(face)));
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
        let Some(wanted) = self.wanted.iter().find(|wanted| wanted.is(&face)) else {
            return Vec::new();
        };
        let gone: Vec<_> = self.ready.extract_if(.., |old| wanted.fits_face(old)).collect();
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

    pub(crate) fn face(&self, display: (f32, f32), pixels_across: f32) -> Option<&Face> {
        let away = |face: &Face| (face.wallpaper.display.unwrap_or_default() - pixels_across).abs();
        self.ready
            .iter()
            .filter(|face| near(face.geometry.display, display))
            .min_by(|one, other| away(one).total_cmp(&away(other)))
    }
}
