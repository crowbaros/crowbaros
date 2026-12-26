use crowbar_actions::apps::{MAX_ICON_SOURCE_EDGE, MAX_PNG_ICON_BYTES, MAX_SVG_ICON_BYTES, draw_icon_at};
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_fs::ReadError;
use image::{ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use std::io::Cursor;
use std::path::Path;

pub(super) const EDGE: u32 = 256;

const PLATE: [u8; 3] = [0xee, 0xf3, 0xf6];
const PLATE_CORNER: f32 = 56.;
const MARK_EDGE: u32 = 184;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const ICO: &[u8] = b"\0\0\x01\0";

pub(crate) fn from_site(bytes: &[u8]) -> Option<Vec<u8>> {
    let pixels = if bytes.starts_with(PNG) {
        draw_icon_at(bytes, false, EDGE)
    } else if bytes.starts_with(ICO) {
        draw_icon_at(&largest_of(bytes)?, false, EDGE)
    } else {
        None
    }?;
    png(pixels)
}

fn largest_of(ico: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::with_format(Cursor::new(ico), ImageFormat::Ico);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    written(&reader.decode().ok()?.into_rgba8())
}

pub(crate) fn cannot_be_one(path: &Path, why: &str) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    format!("“{}” can't be the icon: {why}", super::shortened(&name))
}

pub(crate) fn from_file(path: &Path) -> Result<Vec<u8>, String> {
    let cannot = |why: &str| cannot_be_one(path, why);
    let bytes = crowbar_fs::read_regular_bounded(path, MAX_PNG_ICON_BYTES).map_err(|error| {
        cannot(match error {
            ReadError::NotFound(_) => "it isn't there.",
            ReadError::PermissionDenied(_) => "you aren't allowed to read it.",
            ReadError::NotRegularFile => "it isn't a file.",
            ReadError::TooLarge { .. } => "a PNG is at most 1 MiB, and an SVG at most 256 KiB.",
            ReadError::Io(_) => "it can't be read right now.",
        })
    })?;
    let is_svg = !bytes.starts_with(PNG);
    if is_svg && bytes.len() as u64 > MAX_SVG_ICON_BYTES {
        return Err(cannot("an SVG is at most 256 KiB."));
    }
    draw_icon_at(&bytes, is_svg, EDGE)
        .and_then(png)
        .ok_or_else(|| cannot("it isn't a PNG of up to 1024 pixels a side or an SVG that can be drawn."))
}

pub(crate) fn from_catalog(app: &CatalogApp) -> Option<Vec<u8>> {
    if !app.found.entry.app.plate {
        return png(app.draw_icon(EDGE)?);
    }
    let mark = RgbaImage::from_raw(MARK_EDGE, MARK_EDGE, app.draw_icon(MARK_EDGE)?)?;
    let mut plate = RgbaImage::from_fn(EDGE, EDGE, |x, y| {
        let past = |at: u32| (PLATE_CORNER - (at.min(EDGE - 1 - at) as f32 + 0.5)).max(0.);
        let inside = (PLATE_CORNER - past(x).hypot(past(y)) + 0.5).clamp(0., 1.);
        let [red, green, blue] = PLATE;
        Rgba([red, green, blue, (inside * 255.).round() as u8])
    });
    let margin = i64::from((EDGE - MARK_EDGE) / 2);
    image::imageops::overlay(&mut plate, &mark, margin, margin);
    written(&plate)
}

fn png(pixels: Vec<u8>) -> Option<Vec<u8>> {
    let is_seen = pixels.iter().skip(3).step_by(4).any(|alpha| *alpha > 0);
    written(&RgbaImage::from_raw(EDGE, EDGE, pixels).filter(|_| is_seen)?)
}

fn written(picture: &RgbaImage) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    picture.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).ok()?;
    Some(bytes)
}
