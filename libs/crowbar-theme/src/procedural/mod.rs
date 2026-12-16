// SPDX-License-Identifier: MIT
//! Trusted, deterministic artwork drawn at the physical display size.

mod afterglow;
mod artwork;
mod bloom;
mod color;
mod dusk;
mod ember;
mod evergreen;
mod field;
mod glacier;
mod graphite;
mod patch;
mod porcelain;
mod random;
mod relief;
mod shape;
#[cfg(test)]
mod tests;

const ASPECT: f32 = 16.0 / 9.0;

/// Bump when a painter changes the pixels of an existing study at any size.
pub const RENDER_VERSION: u32 = 1;

/// Maximum width or height of one render, in physical pixels.
pub const MAX_EDGE: u32 = 16_384;
/// Maximum pixel count of one render, including the visible crop only.
pub const MAX_PIXELS: u64 = 33_554_432;

type Painter = fn(&Frame<'_>) -> Option<Vec<u8>>;

fn painter(family: &str, file: &str) -> Option<Painter> {
    match family {
        "afterglow" => afterglow::painter(file),
        "dusk" => dusk::painter(file),
        "ember" => ember::painter(file),
        "evergreen" => evergreen::painter(file),
        "glacier" => glacier::painter(file),
        "graphite" => graphite::painter(file),
        "porcelain" => porcelain::painter(file),
        _ => None,
    }
}

/// Whether this exact family ID and wallpaper filename have a built-in renderer.
/// The caller establishes that the selection is bundled artwork.
pub fn supports(family: &str, file: &str) -> bool {
    painter(family, file).is_some()
}

/// Draw a centered cover crop as row-major, opaque sRGB RGBA8 on the calling thread.
///
/// Returns `None` for unknown artwork, zero or excessive dimensions, cancellation,
/// or a failed frame allocation. Run off the UI thread with a cheap cancellation check.
pub fn render(family: &str, file: &str, width: u32, height: u32, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    let paint = painter(family, file)?;
    let frame = Frame::new(width, height, cancelled)?;
    frame.check()?;
    let pixels = paint(&frame)?;
    frame.check()?;
    Some(pixels)
}

struct Frame<'a> {
    width: usize,
    height: usize,
    full_width: f32,
    full_height: f32,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Frame<'a> {
    fn new(width: u32, height: u32, cancelled: &'a dyn Fn() -> bool) -> Option<Self> {
        if !(1..=MAX_EDGE).contains(&width)
            || !(1..=MAX_EDGE).contains(&height)
            || u64::from(width) * u64::from(height) > MAX_PIXELS
        {
            return None;
        }
        Some(Self {
            width: width as usize,
            height: height as usize,
            full_width: (width as f32).max(height as f32 * ASPECT),
            full_height: (height as f32).max(width as f32 / ASPECT),
            cancelled,
        })
    }

    fn check(&self) -> Option<()> {
        (!(self.cancelled)()).then_some(())
    }

    fn x(&self, col: usize) -> f32 {
        (col as f32 + 0.5 + (self.full_width - self.width as f32) * 0.5) / self.full_width
    }

    fn y(&self, row: usize) -> f32 {
        (row as f32 + 0.5 + (self.full_height - self.height as f32) * 0.5) / self.full_height
    }

    fn project(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x - 0.5) * f64::from(self.full_width) + self.width as f64 * 0.5,
            (y - 0.5) * f64::from(self.full_height) + self.height as f64 * 0.5,
        )
    }

    fn output(&self) -> Option<Vec<u8>> {
        self.check()?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(self.width * self.height * 4).ok()?;
        Some(bytes)
    }

    fn plane<T: Copy>(&self, value: T) -> Option<Vec<T>> {
        self.check()?;
        let mut plane = Vec::new();
        plane.try_reserve_exact(self.width * self.height).ok()?;
        for _ in 0..self.height {
            self.check()?;
            plane.resize(plane.len() + self.width, value);
        }
        Some(plane)
    }

    fn copy_mask(&self, source: &[u8]) -> Option<Vec<u8>> {
        self.check()?;
        let mut mask = Vec::new();
        mask.try_reserve_exact(source.len()).ok()?;
        for row in source.chunks_exact(self.width) {
            self.check()?;
            mask.extend_from_slice(row);
        }
        Some(mask)
    }
}
