// SPDX-License-Identifier: MIT
mod geometry;
use crate::vips;

pub(crate) use geometry::project;

use crate::handoff::Fingerprint;
use crowbar_markup::PixelRect;
use image::{DynamicImage, RgbaImage, metadata::Orientation};
use std::{
    fs::File,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const OVERVIEW: u32 = 2048;

#[derive(Debug)]
enum Reader {
    Picture { file: File, fingerprint: Fingerprint },
    Frame(crate::animation::Animation),
}

#[derive(Debug)]
struct Source {
    reader: Reader,
    raw: (u32, u32),
    orientation: Orientation,
}

#[derive(Clone, Debug)]
pub(crate) struct Original {
    source: Arc<Source>,
    turns: u8,
}

pub(crate) fn full((width, height): (u32, u32)) -> PixelRect {
    PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    }
}

pub(crate) fn fit((width, height): (u32, u32), edge: u32) -> (u32, u32) {
    let scale = f64::from(edge) / f64::from(width.max(height));
    let side = |n| (f64::from(n) * scale.min(1.)).round().max(1.) as u32;
    (side(width), side(height))
}

impl Source {
    fn check(&self, cancelled: &AtomicBool) -> Result<(), String> {
        if cancelled.load(Ordering::Acquire) {
            return Err("Reading this picture was cancelled.".into());
        }
        if let Reader::Picture { file, fingerprint } = &self.reader
            && !file.metadata().is_ok_and(|meta| Fingerprint::of(&meta) == *fingerprint)
        {
            return Err("The picture changed. Reopen it to see the new pixels.".into());
        }
        Ok(())
    }
}

impl Original {
    pub(crate) fn open(file: File, cancelled: &AtomicBool) -> Result<Self, String> {
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        let fingerprint = Fingerprint::of(&metadata);
        let (raw, orientation) = vips::inspect(&file, cancelled)?;
        let source = Arc::new(Source {
            reader: Reader::Picture { file, fingerprint },
            raw,
            orientation,
        });
        source.check(cancelled)?;
        Ok(Self { source, turns: 0 })
    }

    pub(crate) fn animation(animation: &crate::animation::Animation) -> Option<Self> {
        let raw = animation.summary.dimensions;
        (animation.dimensions() != raw).then(|| Self {
            source: Arc::new(Source {
                reader: Reader::Frame(animation.clone()),
                raw,
                orientation: Orientation::NoTransforms,
            }),
            turns: 0,
        })
    }

    pub(crate) fn rotated(&self, turns: u8) -> Self {
        Self {
            source: self.source.clone(),
            turns: turns % 4,
        }
    }

    fn orientation(&self) -> Orientation {
        geometry::rotate(self.source.orientation, self.turns)
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        geometry::oriented(self.source.raw, self.orientation())
    }

    pub(crate) fn source_bounds(&self, rect: PixelRect) -> Option<PixelRect> {
        geometry::original(
            rect,
            self.rotated(0).dimensions(),
            geometry::rotate(Orientation::NoTransforms, self.turns),
        )
    }

    pub(crate) fn overview(&self, cancelled: &Arc<AtomicBool>) -> Result<RgbaImage, String> {
        let size = self.dimensions();
        self.region(full(size), fit(size, OVERVIEW), cancelled)
    }

    pub(crate) fn region(
        &self,
        selection: PixelRect,
        output: (u32, u32),
        cancelled: &Arc<AtomicBool>,
    ) -> Result<RgbaImage, String> {
        let orientation = self.orientation();
        let rect = geometry::original(selection, self.source.raw, orientation)
            .ok_or("The selection is outside this picture.")?;
        let output = geometry::oriented(output, orientation);
        self.source.check(cancelled)?;
        let rgba = match &self.source.reader {
            Reader::Picture { file, .. } => vips::read_region(file, self.source.raw, rect, output, cancelled)?,
            Reader::Frame(frame) => frame.region(rect, output, cancelled.clone())?,
        };
        self.source.check(cancelled)?;
        let mut pixels = DynamicImage::ImageRgba8(rgba);
        pixels.apply_orientation(orientation);
        Ok(pixels.into_rgba8())
    }

    pub(crate) fn save(&self, selection: PixelRect, out: &File) -> Result<(), String> {
        let orientation = self.orientation();
        let rect = geometry::original(selection, self.source.raw, orientation)
            .ok_or("The selection is outside this picture.")?;
        let cancelled = AtomicBool::new(false);
        self.source.check(&cancelled)?;
        let Reader::Picture { file, .. } = &self.source.reader else {
            return Err("Select a smaller area to save this animation frame.".into());
        };
        vips::save(file, rect, orientation, out, &cancelled)?;
        self.source.check(&cancelled)
    }
}
