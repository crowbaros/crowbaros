// SPDX-License-Identifier: MIT
use super::{EXPORT, child, crop, failure, reserve};
use crowbar_markup::PixelRect;
use image::RgbaImage;
use std::{
    fs::File,
    io::{BufReader, Read, Seek},
    sync::atomic::{AtomicBool, Ordering},
};

const STREAM: &str = ".png[strip,compression=0,bitdepth=8]";
const INVALID: &str = "The decoder returned an incomplete picture.";

pub(crate) fn read_bands(
    file: &File,
    rect: PixelRect,
    lines: u32,
    cancelled: &AtomicBool,
    accept: impl FnMut(u32, RgbaImage) -> Result<(), String>,
) -> Result<(), String> {
    let _permit = reserve(cancelled)?;
    child::stream_bounded("vips", &crop(rect, STREAM), EXPORT, file, cancelled, |reader| {
        decode(reader, (rect.width, rect.height), lines, cancelled, accept)
    })
    .map_err(failure)?
}

fn decode(
    source: impl Read + Seek,
    size: (u32, u32),
    lines: u32,
    cancelled: &AtomicBool,
    mut accept: impl FnMut(u32, RgbaImage) -> Result<(), String>,
) -> Result<(), String> {
    let (width, height) = size;
    if width == 0 || height == 0 || lines == 0 || u64::from(width) * u64::from(lines) > super::REGION_PIXELS {
        return Err(INVALID.into());
    }
    let mut decoder = png::Decoder::new(BufReader::new(source));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|_| INVALID)?;
    let (color, depth) = reader.output_color_type();
    if reader.info().size() != size
        || reader.info().interlaced
        || reader.info().animation_control.is_some()
        || depth != png::BitDepth::Eight
        || color == png::ColorType::Indexed
    {
        return Err(INVALID.into());
    }
    let channels = color.samples();
    for top in (0..height).step_by(lines as usize) {
        let mut band = RgbaImage::new(width, lines.min(height - top));
        for line in band.chunks_exact_mut(width as usize * 4) {
            if cancelled.load(Ordering::Acquire) {
                return Err("Reading this picture was cancelled.".into());
            }
            let row = reader.next_row().map_err(|_| INVALID)?.ok_or(INVALID)?;
            if row.data().len() != width as usize * channels {
                return Err(INVALID.into());
            }
            if channels == 4 {
                line.copy_from_slice(row.data());
                continue;
            }
            for (into, pixel) in line
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row.data().chunks_exact(channels))
            {
                *into = match *pixel {
                    [g] => [g, g, g, 255],
                    [g, a] => [g, g, g, a],
                    [r, g, b] => [r, g, b, 255],
                    _ => return Err(INVALID.into()),
                };
            }
        }
        accept(top, band)?;
    }
    reader.finish().map_err(|_| INVALID.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, ImageFormat, Luma, LumaA, Rgb, Rgba};
    use std::io::Cursor;

    #[test]
    fn a_streamed_crop_uses_the_original_coordinates_and_stops_between_bands() {
        let source = RgbaImage::from_fn(43, 29, |x, y| Rgba([x as u8, 128, y as u8, (x * y) as u8]));
        let mut file = tempfile::tempfile().unwrap();
        source.write_to(&mut file, ImageFormat::Png).unwrap();
        let crop = PixelRect {
            x: 9,
            y: 7,
            width: 31,
            height: 17,
        };
        let stop = AtomicBool::new(false);
        let mut pixels = Vec::new();
        read_bands(&file, crop, 6, &stop, |offset, band| {
            assert_eq!(pixels.len(), (offset * crop.width * 4) as usize);
            pixels.extend(band.into_raw());
            Ok(())
        })
        .unwrap();
        let expected = image::imageops::crop_imm(&source, 9, 7, 31, 17).to_image();
        assert_eq!(pixels, expected.into_raw());
        assert!(
            read_bands(&file, crop, 6, &stop, |offset, _| {
                assert_eq!(offset, 0);
                stop.store(true, Ordering::Release);
                Ok(())
            })
            .is_err()
        );
    }

    #[test]
    fn scanlines_keep_straight_alpha_and_every_row_in_order_including_the_short_last_band() {
        let dimensions = (17, 5);
        let input = [
            DynamicImage::ImageLuma8(ImageBuffer::from_fn(17, 5, |x, y| Luma([(x + y) as u8]))),
            DynamicImage::ImageLumaA8(ImageBuffer::from_fn(17, 5, |x, y| LumaA([x as u8, y as u8]))),
            DynamicImage::ImageRgb8(ImageBuffer::from_fn(17, 5, |x, y| Rgb([x as u8, y as u8, 255]))),
            DynamicImage::ImageRgba8(ImageBuffer::from_fn(17, 5, |x, y| Rgba([x as u8, 90, 111, y as u8]))),
        ];
        for image in input {
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, ImageFormat::Png).unwrap();
            let bytes = bytes.into_inner();
            let stop = AtomicBool::new(false);
            for lines in 1..=6 {
                let mut pixels = Vec::new();
                decode(Cursor::new(&bytes), dimensions, lines, &stop, |y, band| {
                    assert_eq!(pixels.len(), (17 * y * 4) as usize);
                    assert_eq!(band.dimensions(), (17, lines.min(5 - y)));
                    pixels.extend_from_slice(band.as_raw());
                    Ok(())
                })
                .unwrap();
                assert_eq!(pixels, image.to_rgba8().into_raw());
            }
            for size in [(17, 6), (16, 5)] {
                assert!(decode(Cursor::new(&bytes), size, 2, &stop, |_, _| panic!("wrong size")).is_err());
            }
            assert!(
                decode(
                    Cursor::new(&bytes[..bytes.len() - 12]),
                    dimensions,
                    2,
                    &stop,
                    |_, _| Ok(())
                )
                .is_err()
            );
            assert!(
                decode(Cursor::new(&bytes), dimensions, 1, &stop, |top, _| {
                    assert_eq!(top, 0);
                    stop.store(true, Ordering::Release);
                    Ok(())
                })
                .is_err()
            );
        }
    }
}
