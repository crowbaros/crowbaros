// SPDX-License-Identifier: MIT
use super::{FONT, Markup, Picture, PixelRect, QuoteRegion, QuoteRequest, Raster, large_image, quote};
use crowbar_fs::FileTarget;
use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const CLIPBOARD_BYTES: usize = 128 << 20;
const CLIPBOARD_LIMIT: &str = "This full-resolution PNG exceeds the clipboard budget. Save a copy instead.";

struct Clipboard {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for Clipboard {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        if self.exceeded || chunk.len() > self.limit - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other(CLIPBOARD_LIMIT));
        }
        let required = self.bytes.len() + chunk.len();
        if required > self.bytes.capacity() {
            let capacity = self.bytes.capacity().saturating_mul(2).max(required).min(self.limit);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) struct Output {
    pub(super) picture: Picture,
    pub(super) native: Option<PixelRect>,
    pub(super) original: Option<large_image::Original>,
    pub(super) turns: u8,
}

impl Raster {
    pub(crate) fn pixels(&self) -> Result<RgbaImage, String> {
        crate::image_document::check_dimensions(self.width, self.height)?;
        let mut rgba = self.image.as_bytes(0).ok_or("No image is visible.")?.to_vec();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        RgbaImage::from_raw(self.width, self.height, rgba).ok_or_else(|| "Incomplete image.".into())
    }

    pub(super) fn output(&self) -> Result<Output, String> {
        Ok(Output {
            picture: Picture::new(Arc::new(self.pixels()?), FONT),
            native: None,
            original: self.original.clone(),
            turns: self.turns,
        })
    }

    pub(crate) fn clipboard(&self, cancelled: &Arc<AtomicBool>) -> Result<Vec<u8>, String> {
        self.clipboard_with_limit(cancelled, CLIPBOARD_BYTES)
    }

    fn clipboard_with_limit(&self, cancelled: &Arc<AtomicBool>, limit: usize) -> Result<Vec<u8>, String> {
        let mut png = Clipboard {
            bytes: Vec::new(),
            limit,
            exceeded: false,
        };
        let result = if let Some(source) = &self.original {
            source.write_png(&self.output()?.picture, None, &mut png, cancelled)
        } else {
            encode(&mut png, &self.pixels()?)
        };
        if png.exceeded {
            return Err(CLIPBOARD_LIMIT.into());
        }
        result?;
        Ok(png.bytes)
    }
}

impl Markup {
    pub(super) fn output(&self) -> Output {
        let mut picture = self.editor.picture().clone();
        if let Some(crop) = self.selection() {
            picture.crop = crop;
        }
        Output {
            picture,
            native: self.native_selection(),
            original: self.original.clone(),
            turns: self.turns,
        }
    }

    pub(crate) fn offer_request(&self) -> QuoteRequest {
        if self.selection().is_some() || self.edited() {
            self.output().locate(self.request.clone())
        } else {
            self.request.clone()
        }
    }
}

impl Output {
    fn region(&self) -> Option<QuoteRegion> {
        let crop = self.picture.source_bounds()?;
        let size = self.picture.source.dimensions();
        let PixelRect { x, y, width, height } = if let Some(source) = &self.original {
            source.source_bounds(
                self.native
                    .or_else(|| large_image::project(crop, size, source.dimensions()))?,
            )?
        } else {
            large_image::unrotate(crop, size, self.turns)?
        };
        Some(QuoteRegion { x, y, width, height })
    }

    fn locate(&self, mut request: QuoteRequest) -> QuoteRequest {
        let QuoteRequest::Submit { metadata, .. } = &mut request;
        metadata.region = self.region();
        request
    }

    pub(super) fn attachment(&self, label: &str, cancelled: &Arc<AtomicBool>) -> Result<quote::QuoteImage, String> {
        let pixels = match &self.original {
            Some(source) => source.attachment(&self.picture, self.native, cancelled)?,
            None => self.picture.render().map_err(|e| e.to_string())?,
        };
        quote::png(&pixels, label)
    }

    pub(super) fn submit(&self, request: QuoteRequest, cancelled: &Arc<AtomicBool>) -> Result<QuoteRequest, String> {
        let mut request = self.locate(request);
        let QuoteRequest::Submit { images, .. } = &mut request;
        images.push(self.attachment("Viewer selection", cancelled)?);
        Ok(request)
    }

    fn write(&self, file: &File, cancelled: &Arc<AtomicBool>) -> Result<(), String> {
        if let Some(source) = &self.original {
            source.save(&self.picture, self.native, file, cancelled)
        } else {
            let pixels = self.picture.render().map_err(|e| e.to_string())?;
            encode(file, &pixels)
        }
    }

    pub(super) fn save(&self, path: &Path, cancelled: &Arc<AtomicBool>) -> Result<FileTarget, String> {
        publish(path, |file| self.write(file, cancelled))
    }
}

fn encode(file: impl Write, pixels: &RgbaImage) -> Result<(), String> {
    PngEncoder::new(file)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())
}

pub(crate) fn save_copy(path: &Path, pixels: &RgbaImage) -> Result<FileTarget, String> {
    publish(path, |file| encode(file, pixels))
}

fn publish(path: &Path, write: impl FnOnce(&File) -> Result<(), String>) -> Result<FileTarget, String> {
    if !path.is_absolute() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
        return Err("Choose a new name ending in .png.".into());
    }
    let target = FileTarget::inspect(path).map_err(|e| e.to_string())?;
    if target.exists() {
        return Err("That file already exists. Choose a new name for your copy.".into());
    }
    let output = tempfile::NamedTempFile::new_in(target.path().parent().ok_or("Choose a folder.")?)
        .map_err(|e| e.to_string())?;
    write(output.as_file())?;
    output.as_file().sync_all().map_err(|e| e.to_string())?;
    target.verify().map_err(|e| e.to_string())?;
    let saved = output.persist_noclobber(target.path()).map_err(|e| e.to_string())?;
    let _ = crowbar_fs::sync_parent_dir(target.path());
    let result = FileTarget::inspect(target.path()).map_err(|e| e.to_string())?;
    if crate::fingerprint::Fingerprint::read(result.path())
        != Some(crate::fingerprint::Fingerprint::of(
            &saved.metadata().map_err(|e| e.to_string())?,
        ))
    {
        return Err("The destination changed while saving this copy.".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn the_clipboard_never_accepts_a_chunk_beyond_its_limit(
            limit in 0usize..4096,
            lengths in proptest::collection::vec(0usize..256, 0..80)
        ) {
            let mut png = Clipboard { bytes: Vec::new(), limit, exceeded: false };
            let mut total = 0;
            for length in lengths {
                let before = png.bytes.len();
                total += length;
                let result = png.write_all(&vec![1; length]);
                if total > limit {
                    prop_assert!(png.exceeded && result.is_err());
                    prop_assert_eq!(png.bytes.len(), before);
                    prop_assert!(png.write_all(&[2]).is_err());
                    break;
                }
                prop_assert!(result.is_ok() && !png.exceeded);
                prop_assert_eq!(png.bytes.len(), total);
                prop_assert!(png.bytes.capacity() <= limit);
            }
        }
    }

    #[test]
    fn the_clipboard_limit_applies_while_encoding_native_and_rotated_pixels() {
        let file = tempfile::Builder::new().suffix(".svg").tempfile().unwrap();
        std::fs::write(file.path(), r#"<svg xmlns="http://www.w3.org/2000/svg" width="8192" height="32"><rect width="8192" height="32" fill="blue"/></svg>"#).unwrap();
        let image = crate::image_document::load_image(file.path()).unwrap();
        let cancel = Arc::default();
        for raster in [
            Raster::new(25, 15, vec![4; 25 * 15 * 4]).unwrap(),
            Raster::photo(&image, 0, 0).unwrap(),
            Raster::photo(&image, 0, 1).unwrap(),
        ] {
            let complete = raster.clipboard(&cancel).unwrap();
            let decoded = image::load_from_memory(&complete).unwrap();
            assert_eq!((decoded.width(), decoded.height()), raster.dimensions());
            assert_eq!(raster.clipboard_with_limit(&cancel, complete.len()).unwrap(), complete);
            assert_eq!(
                raster.clipboard_with_limit(&cancel, complete.len() - 1).unwrap_err(),
                CLIPBOARD_LIMIT
            );
        }
    }
}
