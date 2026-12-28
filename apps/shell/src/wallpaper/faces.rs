// SPDX-License-Identifier: MIT

use crate::theme::Wallpaper;
use crowbar_theme::{lock_screen::ClockDim, style::SurfaceStyle, wallpaper::Info};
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

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Picture {
    Supplied(Info),
    Builtin(Wallpaper),
    Plain,
}

#[derive(Clone)]
pub(crate) struct Wanted {
    pub(crate) pictures: Vec<Picture>,
    pub(crate) geometry: Geometry,
    pub(crate) palette: UiPalette,
    pub(crate) style: SurfaceStyle,
    pub(crate) clock_dim: ClockDim,
    pub(crate) wallpaper: SampleWallpaper,
}

impl Wanted {
    pub(crate) fn finished(self) -> Finished {
        Finished {
            pictures: self.pictures,
            face: Face::new(self.geometry, self.palette, self.style, self.wallpaper, self.clock_dim),
        }
    }

    fn fits(&self, geometry: &Geometry, wallpaper: &SampleWallpaper) -> bool {
        near(self.geometry.display, geometry.display) && self.wallpaper.display == wallpaper.display
    }

    fn replaces(&self, old: &Finished) -> bool {
        self.pictures == old.pictures && self.fits(&old.face.geometry, &old.face.wallpaper)
    }

    fn is(&self, Finished { pictures, face }: &Finished) -> bool {
        self.pictures == *pictures
            && self.geometry == face.geometry
            && self.palette == face.palette
            && self.style == face.style
            && self.clock_dim == face.clock_dim
            && self.wallpaper == face.wallpaper
    }
}

fn near(one: (f32, f32), other: (f32, f32)) -> bool {
    (one.0 - other.0).abs() <= 1. && (one.1 - other.1).abs() <= 1.
}

pub(crate) struct Finished {
    pictures: Vec<Picture>,
    face: Face,
}

#[derive(Default)]
pub(crate) struct Faces {
    screens: HashMap<DisplayId, Screen>,
    wanted: Vec<Wanted>,
    ready: Vec<Finished>,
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

    pub(crate) fn want(&mut self, wanted: Vec<Wanted>) -> Vec<Arc<RenderImage>> {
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
        let gone = self
            .ready
            .extract_if(.., |old| !wanted.iter().any(|kept| kept.replaces(old)))
            .collect();
        self.unused(gone)
    }

    pub(crate) fn wait_for(&mut self, artwork: Wallpaper) -> Vec<Arc<RenderImage>> {
        let gone = self.want(Vec::new());
        self.waiting = Some(artwork);
        gone
    }

    pub(crate) fn keep(&mut self, saved: &[Picture]) -> Option<Vec<Arc<RenderImage>>> {
        self.waiting = None;
        self.wanted.retain(|wanted| saved.starts_with(&wanted.pictures));
        let gone: Vec<_> = self
            .ready
            .extract_if(.., |old| !saved.starts_with(&old.pictures))
            .collect();
        (!gone.is_empty()).then(|| self.unused(gone))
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
            .find(|wanted| !self.ready.iter().any(|ready| wanted.is(ready)))?
            .clone();
        self.running = true;
        Some(next)
    }

    pub(crate) fn finish(&mut self, made: Finished) -> Vec<Arc<RenderImage>> {
        self.running = false;
        let Some(wanted) = self.wanted.iter().find(|wanted| wanted.is(&made)) else {
            return Vec::new();
        };
        let gone = self.ready.extract_if(.., |old| wanted.replaces(old)).collect();
        self.ready.push(made);
        self.unused(gone)
    }

    fn unused(&self, gone: Vec<Finished>) -> Vec<Arc<RenderImage>> {
        gone.iter()
            .flat_map(Self::images)
            .filter(|image| !self.ready.iter().flat_map(Self::images).any(|kept| kept.id == image.id))
            .cloned()
            .collect()
    }

    fn images(Finished { face, .. }: &Finished) -> impl Iterator<Item = &Arc<RenderImage>> {
        let picture = face.wallpaper.image.as_ref().map(|(image, _)| image);
        picture.into_iter().chain(face.backing.image())
    }

    pub(crate) fn face(&self, display: (f32, f32), pixels_across: f32) -> Option<&Face> {
        let away = |face: &Face| (face.wallpaper.display.unwrap_or_default() - pixels_across).abs();
        self.ready
            .iter()
            .map(|ready| &ready.face)
            .filter(|face| near(face.geometry.display, display))
            .min_by(|one, other| away(one).total_cmp(&away(other)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::launcher::TimeFormat;
    use crowbar_theme::{ActiveTheme, lock_screen::LockScreenLayout};

    #[test]
    fn an_image_goes_with_the_last_display_that_draws_it() {
        let active = ActiveTheme::fallback();
        let rgba = [[255, 255, 255, 255], [0, 0, 0, 255]].concat().repeat(32 * 9);
        let image = crowbar_ui::render_wallpaper(32, 18, rgba).unwrap();
        let wanted = |display: (f32, f32)| Wanted {
            pictures: vec![Picture::Plain],
            geometry: Geometry::new(LockScreenLayout::Centered, display, TimeFormat::TwelveHour),
            palette: UiPalette::from_active(&active),
            style: active.contrast.surface_style(active.visuals),
            clock_dim: active.lock_screen.clock_dim,
            wallpaper: SampleWallpaper {
                image: Some((image.clone(), (32, 18))),
                display: Some(display.0),
                ..SampleWallpaper::default()
            },
        };
        let both = [wanted((1280., 800.)), wanted((1920., 1080.))];
        let mut faces = Faces::default();
        assert!(faces.want(both.to_vec()).is_empty());
        while let Some(next) = faces.start() {
            assert!(faces.finish(next.finished()).is_empty());
        }
        let shade = |faces: &Faces, display: (f32, f32)| {
            let face = faces.face(display, display.0).unwrap();
            face.backing.image().unwrap().id
        };
        let ids = |gone: Vec<Arc<RenderImage>>| gone.iter().map(|image| image.id).collect::<Vec<_>>();
        let (first, second) = (shade(&faces, (1280., 800.)), shade(&faces, (1920., 1080.)));
        assert_eq!(ids(faces.want(both[..1].to_vec())), [second]);
        assert_eq!(ids(faces.want(Vec::new())), [image.id, first]);
    }
}
