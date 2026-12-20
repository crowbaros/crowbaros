// SPDX-License-Identifier: MIT

use super::{Kind, MAX_FRAME_BYTES, buffer};
use crowbar_markup::PixelRect;
use std::ops::Range;

const OVERVIEW_EDGE: u32 = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct View {
    pub(super) rect: PixelRect,
    pub(super) output: (u32, u32),
}

impl View {
    pub(super) fn whole(kind: Kind, (width, height): (u32, u32)) -> Self {
        let longest = width.max(height);
        let budget = match kind {
            Kind::Gif => MAX_FRAME_BYTES as u64 / 4,
            Kind::WebP => crate::vips::REGION_PIXELS,
        };
        let output = if longest <= 16_384 && u64::from(width) * u64::from(height) <= budget {
            (width, height)
        } else {
            let side = |extent| {
                let scaled = u64::from(extent) * u64::from(OVERVIEW_EDGE);
                ((scaled + u64::from(longest / 2)) / u64::from(longest)).max(1) as u32
            };
            (side(width), side(height))
        };
        Self {
            rect: PixelRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            output,
        }
    }
}

pub(super) struct Canvas {
    pub(super) view: View,
    pub(super) x: Vec<u32>,
    pub(super) y: Vec<u32>,
    pub(super) rgba: Vec<u8>,
}

impl Canvas {
    pub(super) fn new(view: View) -> Result<Self, String> {
        let PixelRect { x, y, width, height } = view.rect;
        let (w, h) = view.output;
        let bytes = super::frame_bytes(view.output, image::Limits::no_limits())?;
        Ok(Self {
            view,
            x: samples(x, width, w),
            y: samples(y, height, h),
            rgba: buffer(bytes)?,
        })
    }
}

fn samples(start: u32, span: u32, count: u32) -> Vec<u32> {
    (0..count)
        .map(|index| {
            let pixel = (2 * u64::from(index) + 1) * u64::from(span) / (2 * u64::from(count));
            start + pixel as u32
        })
        .collect()
}

pub(super) fn coverage(samples: &[u32], start: u32, length: u32) -> Range<usize> {
    samples.partition_point(|&p| p < start)..samples.partition_point(|&p| p < start + length)
}
