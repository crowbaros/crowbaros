use super::QuoteImage;
use base64::Engine as _;
use crowbar_protocol::{lever::THUMBNAIL_MAX_EDGE, quote::MAX_IMAGE_BYTES};
use image::{DynamicImage, Rgba, RgbaImage, buffer::ConvertBuffer as _, codecs::png::PngEncoder};
use std::borrow::Cow;

pub const MAX_EDGE: u32 = 1920;

pub fn dimensions(width: u32, height: u32) -> (u32, u32) {
    fit(width, height, MAX_EDGE)
}

fn fit(width: u32, height: u32, edge: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let longest = width.max(height);
    if longest <= edge {
        return (width, height);
    }
    let scale = |n: u32| ((u64::from(n) * u64::from(edge) / u64::from(longest)) as u32).max(1);
    (scale(width), scale(height))
}

fn fitted(pixels: &RgbaImage, target: (u32, u32)) -> Cow<'_, RgbaImage> {
    if pixels.dimensions() == target {
        Cow::Borrowed(pixels)
    } else {
        Cow::Owned(resized(pixels, target))
    }
}

fn resized(pixels: &RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    let span = |i: u32, source: u32, target: u32| {
        let boundary = |n| (u64::from(n) * u64::from(source)).div_ceil(u64::from(target)) as u32;
        boundary(i)..boundary(i + 1)
    };
    RgbaImage::from_fn(width, height, |x, y| {
        let columns = span(x, pixels.width(), width);
        let rows = span(y, pixels.height(), height);
        let count = rows.len() as u64 * columns.len() as u64;
        let mut rgb = [0_u64; 3];
        let mut alpha = 0;
        for row in rows {
            for column in columns.clone() {
                let [r, g, b, a] = pixels[(column, row)].0.map(u64::from);
                rgb[0] += r * a;
                rgb[1] += g * a;
                rgb[2] += b * a;
                alpha += a;
            }
        }
        if alpha == 0 {
            return Rgba([0; 4]);
        }
        let [r, g, b] = rgb.map(|sum| ((sum + alpha / 2) / alpha) as u8);
        Rgba([r, g, b, ((alpha + count / 2) / count) as u8])
    })
}

fn encode(write: impl FnOnce(PngEncoder<&mut Vec<u8>>) -> image::ImageResult<()>) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    write(PngEncoder::new(&mut bytes)).map_err(|_| "Could not encode the selected image.")?;
    Ok((bytes.len() <= MAX_IMAGE_BYTES).then(|| base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn encode_pixels(pixels: &RgbaImage) -> Result<Option<String>, String> {
    let grayscale = pixels.pixels().all(|p| p[0] == p[1] && p[1] == p[2]);
    let opaque = pixels.pixels().all(|p| p[3] == 255);
    let compact = match (grayscale, opaque) {
        (true, true) => DynamicImage::ImageLuma8(pixels.convert()),
        (true, false) => DynamicImage::ImageLumaA8(pixels.convert()),
        (false, true) => DynamicImage::ImageRgb8(pixels.convert()),
        (false, false) => return encode(|encoder| pixels.write_with_encoder(encoder)),
    };
    encode(|encoder| compact.write_with_encoder(encoder))
}

fn prepare(pixels: &RgbaImage) -> Result<(Cow<'_, RgbaImage>, String), String> {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return Err("Select a nonempty image.".into());
    }
    let target = dimensions(width, height);
    let first = fitted(pixels, target);
    if let Some(data) = encode_pixels(&first)? {
        return Ok((first, data));
    }
    for edge in [1280, 960, 640]
        .into_iter()
        .filter(|&edge| edge < target.0.max(target.1))
    {
        let smaller = resized(&first, fit(width, height, edge));
        if let Some(data) = encode_pixels(&smaller)? {
            return Ok((Cow::Owned(smaller), data));
        }
    }
    Err("Select a smaller image to quote.".into())
}

/// Encode a flattened selection for the shell without sending its original file or metadata.
pub fn png(pixels: &RgbaImage, label: &str) -> Result<QuoteImage, String> {
    let (_, data_base64) = prepare(pixels)?;
    Ok(QuoteImage {
        mime_type: "image/png".into(),
        data_base64,
        label: Some(label.into()),
    })
}

pub struct Preview {
    pub width: u32,
    pub height: u32,
    pub png_base64: String,
    pub thumbnail: RgbaImage,
}

impl Preview {
    fn new(pixels: &RgbaImage, png_base64: String) -> Self {
        let (width, height) = pixels.dimensions();
        let thumbnail = fitted(pixels, fit(width, height, THUMBNAIL_MAX_EDGE)).into_owned();
        Self {
            width,
            height,
            png_base64,
            thumbnail,
        }
    }
}

pub fn preview(decoded: DynamicImage) -> Result<Preview, String> {
    let color = decoded.color();
    if color.bytes_per_pixel() > color.channel_count()
        && decoded.width().max(decoded.height()) <= MAX_EDGE
        && let Some(data) = encode(|encoder| decoded.write_with_encoder(encoder))?
    {
        return Ok(Preview::new(&decoded.into_rgba8(), data));
    }
    let rgba = decoded.into_rgba8();
    let (pixels, data) = prepare(&rgba)?;
    Ok(Preview::new(&pixels, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(data: &str) -> DynamicImage {
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
        assert!(bytes.len() <= 2 * 1024 * 1024);
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap()
    }

    fn noise() -> impl FnMut() -> u16 {
        let mut state = 123_u32;
        move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as u16
        }
    }

    proptest::proptest! {
        #[test]
        fn decoder_targets_never_enlarge_or_distort_nonempty_sources(width in 1..=u32::MAX, height in 1..=u32::MAX) {
            let (w, h) = dimensions(width, height);
            proptest::prop_assert!((1..=width).contains(&w) && (1..=height).contains(&h));
            proptest::prop_assert_eq!(w.max(h), width.max(height).min(1920));
            proptest::prop_assert_eq!(dimensions(height, width), (h, w));
            proptest::prop_assert_eq!(dimensions(w, h), (w, h));
            let error = (u64::from(w) * u64::from(height)).abs_diff(u64::from(h) * u64::from(width));
            proptest::prop_assert!(error < u64::from(width.max(height)));
        }
    }

    #[test]
    fn empty_sources_stay_empty_and_extreme_ratios_keep_one_pixel() {
        for (w, h) in [(0, 0), (0, 3456), (3456, 0)] {
            assert_eq!(dimensions(w, h), (0, 0));
            assert!(png(&RgbaImage::new(w, h), "Empty").is_err());
        }
        assert_eq!(dimensions(1, u32::MAX), (1, 1920));
        assert_eq!(dimensions(u32::MAX, u32::MAX), (1920, 1920));
        assert_eq!(dimensions(2713, 151), (1920, 106));
    }

    #[test]
    fn transparent_pixels_round_trip_exactly_and_do_not_tint_visible_neighbors_when_reduced() {
        let colors = [Rgba([255, 23, 0, 0]), Rgba([0, 80, 200, 255])];
        let row = |width| RgbaImage::from_fn(width, 1, |x, _| colors[(x % 2) as usize]);
        let original = row(2);
        assert_eq!(
            decode(&png(&original, "Crop").unwrap().data_base64).into_rgba8(),
            original
        );
        let wide = row(3840);
        let reduced = decode(&png(&wide, "Crop").unwrap().data_base64).into_rgba8();
        assert_eq!(reduced.dimensions(), (1920, 1));
        assert!(reduced.pixels().all(|p| *p == Rgba([0, 80, 200, 128])));
        assert_eq!(wide, row(3840));
    }

    #[test]
    fn removing_redundant_channels_preserves_every_color_and_alpha_value() {
        for (gray, opaque) in [(false, false), (true, false), (false, true), (true, true)] {
            let pixels = RgbaImage::from_fn(256, 3, |x, y| {
                let value = x as u8;
                let blue = if gray { value } else { y as u8 };
                let alpha = if opaque { 255 } else { value };
                Rgba([value, value, blue, alpha])
            });
            let output = png(&pixels, "Selection").unwrap();
            assert!(decode(&output.data_base64).into_rgba8() == pixels);
        }
    }

    #[test]
    fn a_high_depth_png_that_fits_retains_every_channel() {
        let image = DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(16, 8, |x, y| {
            Rgba([x as u16, 65_535 - y as u16, 0x7abc, 0x00fe])
        }));
        let prepared = preview(image.clone()).unwrap();
        assert_eq!(decode(&prepared.png_base64), image);
        assert_eq!(prepared.thumbnail, image.to_rgba8());
    }

    #[test]
    fn a_grayscale_scan_that_fits_does_not_lose_detail_when_expanded_to_rgba() {
        let mut random = noise();
        let scan = DynamicImage::ImageLuma8(image::GrayImage::from_fn(1500, 1200, |_, _| {
            image::Luma([(random() >> 8) as u8])
        }));
        let mut original = Vec::new();
        scan.write_with_encoder(PngEncoder::new(&mut original)).unwrap();
        assert!(original.len() <= MAX_IMAGE_BYTES);
        let expected = scan.to_rgba8();
        let received = preview(scan).unwrap();
        assert_eq!((received.width, received.height), (1500, 1200));
        assert!(decode(&received.png_base64).into_rgba8() == expected);
        assert!(received.png_base64 == png(&expected, "Scan").unwrap().data_base64);
    }

    #[test]
    fn noisy_high_depth_pixels_retry_within_budget_and_preview_the_selected_png() {
        let mut random = noise();
        let source = DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(1024, 992, |_, _| {
            Rgba(std::array::from_fn(|_| random()))
        }));
        let shared = png(&source.to_rgba8(), "Frame").unwrap();
        let final_image = decode(&shared.data_base64);
        assert_eq!((final_image.width(), final_image.height()), (640, 620));
        let received = preview(source).unwrap();
        assert_eq!((received.width, received.height), (640, 620));
        assert!(received.png_base64 == shared.data_base64);
        let reviewed = preview(final_image).unwrap();
        assert_eq!(received.thumbnail.dimensions(), (240, 232));
        assert!(received.thumbnail == reviewed.thumbnail);
        assert!(reviewed.png_base64 == shared.data_base64);
    }
}
