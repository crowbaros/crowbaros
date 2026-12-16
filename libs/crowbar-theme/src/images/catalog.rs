// SPDX-License-Identifier: MIT

use super::wallpaper_pixels;
use image::DynamicImage;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, OnceLock};

const CAPACITY: usize = 5;

struct Entry {
    digest: [u8; 32],
    pixels: OnceLock<Result<DynamicImage, String>>,
}

/// One row of five catalog pictures shared by thumbnail and desktop requests, up to 80 MiB.
#[derive(Default)]
pub struct CatalogImages(Mutex<Vec<Arc<Entry>>>);

impl CatalogImages {
    fn entry(&self, digest: [u8; 32]) -> Arc<Entry> {
        let mut entries = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = if let Some(i) = entries.iter().position(|e| e.digest == digest) {
            entries.remove(i)
        } else {
            if entries.len() == CAPACITY {
                entries.remove(0);
            }
            Arc::new(Entry {
                digest,
                pixels: OnceLock::new(),
            })
        };
        entries.push(entry.clone());
        entry
    }

    /// Requests for identical source bytes share a decode while the entry is resident.
    /// Eviction lets existing readers finish and a later request start a new decode.
    pub fn with_pixels<T>(
        &self,
        bytes: Vec<u8>,
        use_image: impl FnOnce([u8; 32], &DynamicImage) -> T,
    ) -> Result<T, String> {
        let entry = self.entry(Sha256::digest(&bytes).into());
        let image = entry
            .pixels
            .get_or_init(|| wallpaper_pixels(bytes).map(DynamicImage::ImageRgba8));
        image
            .as_ref()
            .map(|image| use_image(entry.digest, image))
            .map_err(Clone::clone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbaImage};
    use std::io::Cursor;

    fn source(color: u8) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::from_pixel(2, 2, image::Rgba([color, 2, 3, 255]))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn concurrent_requests_share_the_same_buffer() {
        let cache = CatalogImages::default();
        let ready = std::sync::Barrier::new(2);
        let load = || {
            cache
                .with_pixels(source(1), |_, image| {
                    ready.wait();
                    image.as_bytes().as_ptr() as usize
                })
                .unwrap()
        };
        std::thread::scope(|scope| {
            let other = scope.spawn(load);
            assert_eq!(load(), other.join().unwrap());
        });
    }

    #[test]
    fn thumbnail_and_desktop_share_one_decode_until_the_source_changes_or_is_evicted() {
        let cache = CatalogImages::default();
        let first = source(1);
        let digest = Sha256::digest(&first).into();
        cache
            .with_pixels(first.clone(), |_, image| super::super::thumbnail_of(image))
            .unwrap();
        let original = cache.entry(digest);
        let pixels = original.pixels.get().unwrap().as_ref().unwrap();
        for color in 2..=CAPACITY as u8 {
            assert_eq!(
                cache
                    .with_pixels(source(color), |_, image| image.as_bytes()[0])
                    .unwrap(),
                color
            );
        }
        cache
            .with_pixels(first, |_, image| assert!(std::ptr::eq(image, pixels)))
            .unwrap();
        assert!(cache.with_pixels(vec![], |_, _| ()).is_err());
        assert!(Arc::ptr_eq(&original, &cache.entry(digest)));
        for color in 10..10 + CAPACITY as u8 {
            cache.with_pixels(source(color), |_, _| ()).unwrap();
        }
        assert!(!Arc::ptr_eq(&original, &cache.entry(digest)));
    }
}
