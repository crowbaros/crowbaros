//! Cursor images from the system's XCursor theme, for the shapes a client
//! names with `wp_cursor_shape_device_v1` and for the compositor's own
//! pointer.
//!
//! A theme is a directory of files named for the cursors, in a directory on
//! the search path (`XCURSOR_PATH`, or the usual places), and may inherit
//! another theme's cursors (its `index.theme`'s `Inherits`). Each file holds
//! the cursor at several nominal sizes; the one nearest the size asked for
//! is taken, and of an animated cursor, its first frame. A cursor not found
//! by its name is looked for by the older X11 names themes also use.
//!
//! The files are the system's, which the compositor trusts as it trusts
//! itself. Even so a file is read only up to a size, and an image only up to
//! a size, so a broken one cannot take the compositor's memory.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};

mod bundled;

use crate::image::Image;
pub(crate) use bundled::CursorStyle;

/// The side of the square drawn where the pointer is, when no client has
/// set an image for it (see `cursor.rs`).
pub const POINTER_SIZE: i32 = 12;
/// The fallback pointer square colour: CrowbarOS Nullkeel Frost (`#D8E5EC`).
pub const POINTER_COLOUR: u32 = 0xffd8_e5ec;

/// The largest cursor file read.
const MAX_FILE: u64 = 16 * 1024 * 1024;
/// The widest and tallest image taken.
const MAX_SIDE: u32 = 512;
/// How deep a theme's inheritance is followed.
const MAX_DEPTH: usize = 8;

const MAGIC: &[u8; 4] = b"Xcur";
const IMAGE_TYPE: u32 = 0xfffd_0002;
const SCALE_ONE: u32 = 120;

/// A cursor's image, and the point of it that is the pointer's position.
#[derive(Debug, PartialEq)]
pub(crate) struct CursorImage {
    pub image: Image,
    pub hotspot: (i32, i32),
}

impl CursorImage {
    pub(crate) fn fallback(&self, rect: crate::geometry::Rect) -> [(crate::geometry::Rect, u32); 2] {
        use crate::geometry::Rect;
        let side = rect.width.min(rect.height).min(POINTER_SIZE);
        let left = rect.x.saturating_add(self.hotspot.0.min(rect.width - side));
        let top = rect.y.saturating_add(self.hotspot.1.min(rect.height - side));
        [
            (Rect::new(left, top, side, side), 0xff10_151a),
            (
                Rect::new(
                    left.saturating_add(1),
                    top.saturating_add(1),
                    (side - 2).max(0),
                    (side - 2).max(0),
                ),
                POINTER_COLOUR,
            ),
        ]
    }
}

/// The image of the nominal size nearest `size` in an XCursor file, or None
/// if the file is not one.
#[cfg(test)]
pub(crate) fn parse(bytes: &[u8], size: u32) -> Option<CursorImage> {
    parse_entry(bytes, size).map(|(_, cursor)| cursor)
}

fn parse_entry(bytes: &[u8], size: u32) -> Option<(u32, CursorImage)> {
    let word = |at: usize| -> Option<u32> {
        let bytes = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    if bytes.get(..4)? != MAGIC {
        return None;
    }
    let header = word(4)? as usize;
    let count = word(12)? as usize;
    // Each table entry: its type, its nominal size, and where it is.
    let entries = (0..count.min(4096)).filter_map(|index| {
        let at = header.checked_add(index.checked_mul(12)?)?;
        Some((word(at)?, word(at + 4)?, word(at + 8)? as usize))
    });
    let (_, nominal, position) = entries
        .filter(|(kind, _, _)| *kind == IMAGE_TYPE)
        .min_by_key(|(_, nominal, _)| nominal.abs_diff(size))?;
    // Image chunk header fields: size, type, nominal size, version, w, h, hotspot, delay.
    let chunk = word(position)? as usize;
    if word(position + 4)? != IMAGE_TYPE {
        return None;
    }
    let (width, height) = (word(position + 16)?, word(position + 20)?);
    let hotspot = (word(position + 24)?, word(position + 28)?);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let start = position.checked_add(chunk)?;
    let length = (width as usize) * (height as usize) * 4;
    let pixels: Vec<u32> = bytes
        .get(start..start.checked_add(length)?)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| u32::from_le_bytes(*pixel))
        .collect();
    let nominal = if nominal == 0 { width.max(height) } else { nominal };
    Some((
        nominal,
        CursorImage {
            image: Image {
                width: width as i32,
                height: height as i32,
                pixels,
            },
            hotspot: (hotspot.0.min(width - 1) as i32, hotspot.1.min(height - 1) as i32),
        },
    ))
}

pub(crate) fn scale_size(size: u32, scale_120: u32) -> u32 {
    let scaled = (u64::from(size) * u64::from(scale_120.max(1)) + 60) / 120;
    scaled.clamp(1, u64::from(MAX_SIDE)) as u32
}

fn resize_arrow(kind: u32, size: u32) -> Option<Rc<CursorImage>> {
    use fulcrum_wire::protocol::cursor_shape_v1::wp_cursor_shape_device_v1::shape;
    let mut image = Image::new(23, 23);
    for y in -11_i32..=11 {
        for x in -11_i32..=11 {
            let (along, across) = match kind {
                shape::EW_RESIZE => (x, y),
                shape::NS_RESIZE => (y, x),
                shape::NESW_RESIZE => ((x - y) * 7 / 10, (x + y) * 7 / 10),
                shape::NWSE_RESIZE => ((x + y) * 7 / 10, (x - y) * 7 / 10),
                _ => return None,
            };
            let (a, b) = (along.abs(), across.abs());
            if a <= 10 && (b <= 1 || a >= 4 && b <= 10 - a) {
                image.pixels[((y + 11) * 23 + x + 11) as usize] = if a <= 9 && (b == 0 || a >= 5 && b <= 9 - a) {
                    0xffff_ffff
                } else {
                    0xff10_1418
                };
            }
        }
    }
    Some(Rc::new(scale_cursor(
        &CursorImage {
            image,
            hotspot: (11, 11),
        },
        size,
        23,
    )))
}

fn fallback_square(scale_120: u32) -> CursorImage {
    let side = scale_size(POINTER_SIZE as u32, scale_120) as i32;
    CursorImage {
        image: Image {
            width: side,
            height: side,
            pixels: vec![POINTER_COLOUR; (side * side) as usize],
        },
        hotspot: (0, 0),
    }
}

fn scale_cursor(cursor: &CursorImage, target_size: u32, source_size: u32) -> CursorImage {
    let source = u64::from(source_size.max(1));
    let target = u64::from(target_size.max(1));
    let scale_dim = |value: i32| -> i32 {
        let scaled = (u64::from(value.max(1) as u32) * target + source / 2) / source;
        scaled.clamp(1, u64::from(MAX_SIDE)) as i32
    };
    let width = scale_dim(cursor.image.width);
    let height = scale_dim(cursor.image.height);
    if width == cursor.image.width && height == cursor.image.height {
        return CursorImage {
            image: cursor.image.clone(),
            hotspot: cursor.hotspot,
        };
    }
    let mut image = Image::new(width, height);
    for y in 0..height {
        let from_y = (i64::from(y) * i64::from(cursor.image.height) / i64::from(height)) as i32;
        for x in 0..width {
            let from_x = (i64::from(x) * i64::from(cursor.image.width) / i64::from(width)) as i32;
            image.pixels[(y * width + x) as usize] =
                cursor.image.pixels[(from_y * cursor.image.width + from_x) as usize];
        }
    }
    let scale_hotspot = |value: i32, from: i32, to: i32| -> i32 {
        let from = u64::from(from.max(1) as u32);
        let to = u64::from(to.max(1) as u32);
        let scaled = (u64::from(value.max(0) as u32) * to + from / 2) / from;
        scaled.min(to - 1) as i32
    };
    CursorImage {
        image,
        hotspot: (
            scale_hotspot(cursor.hotspot.0, cursor.image.width, width),
            scale_hotspot(cursor.hotspot.1, cursor.image.height, height),
        ),
    }
}

/// The names a theme may give a shape, the CSS name first. The shapes are
/// `wp_cursor_shape_device_v1.shape`'s, numbered from 1.
fn names_of(shape: u32) -> &'static [&'static str] {
    const NAMES: [&[&str]; 36] = [
        &["default", "left_ptr"],
        &["context-menu"],
        &["help", "question_arrow", "whats_this"],
        &["pointer", "hand2", "hand1"],
        &["progress", "left_ptr_watch"],
        &["wait", "watch"],
        &["cell", "plus"],
        &["crosshair", "cross"],
        &["text", "xterm"],
        &["vertical-text"],
        &["alias", "dnd-link"],
        &["copy", "dnd-copy"],
        &["move", "fleur"],
        &["no-drop", "dnd-no-drop"],
        &["not-allowed", "crossed_circle"],
        &["grab", "openhand"],
        &["grabbing", "closedhand"],
        &["e-resize", "right_side"],
        &["n-resize", "top_side"],
        &["ne-resize", "top_right_corner"],
        &["nw-resize", "top_left_corner"],
        &["s-resize", "bottom_side"],
        &["se-resize", "bottom_right_corner"],
        &["sw-resize", "bottom_left_corner"],
        &["w-resize", "left_side"],
        &["ew-resize", "sb_h_double_arrow", "h_double_arrow"],
        &["ns-resize", "sb_v_double_arrow", "v_double_arrow"],
        &["nesw-resize", "fd_double_arrow"],
        &["nwse-resize", "bd_double_arrow"],
        &["col-resize", "sb_h_double_arrow"],
        &["row-resize", "sb_v_double_arrow"],
        &["all-scroll", "fleur"],
        &["zoom-in"],
        &["zoom-out"],
        &["dnd-ask", "dnd-copy"],
        &["all-resize", "fleur"],
    ];
    shape
        .checked_sub(1)
        .and_then(|index| NAMES.get(index as usize))
        .copied()
        .unwrap_or(&[])
}

/// The shape a cursor not found falls back to: the arrow.
pub(crate) const DEFAULT_SHAPE: u32 = 1;

struct Files {
    path: Vec<PathBuf>,
    name: String,
    size: u32,
}

enum Source {
    System(Files),
    Bundled(CursorStyle),
}

pub(crate) struct CursorTheme {
    source: Source,
    loaded: HashMap<(u32, u32), Option<Rc<CursorImage>>>,
    squares: HashMap<u32, Rc<CursorImage>>,
}

impl CursorTheme {
    pub(crate) fn new(path: Vec<PathBuf>, name: &str, size: u32) -> CursorTheme {
        Self::from_source(Source::System(Files {
            path,
            name: name.to_owned(),
            size: size.clamp(8, 256),
        }))
    }

    pub(crate) fn bundled(style: CursorStyle) -> Self {
        Self::from_source(Source::Bundled(style))
    }

    pub(crate) fn system_fallback() -> Self {
        crate::log::info!("system cursor unavailable, using the bundled arrow");
        Self::bundled(CursorStyle::default())
    }

    pub(crate) fn style(&self) -> Option<CursorStyle> {
        match self.source {
            Source::System(_) => None,
            Source::Bundled(style) => Some(style),
        }
    }

    fn from_source(source: Source) -> Self {
        let mut squares = HashMap::new();
        squares.insert(SCALE_ONE, Rc::new(fallback_square(SCALE_ONE)));
        CursorTheme {
            source,
            loaded: HashMap::new(),
            squares,
        }
    }

    /// The theme the environment names: `XCURSOR_THEME` and `XCURSOR_SIZE`,
    /// on `XCURSOR_PATH` or the usual places.
    pub(crate) fn from_environment() -> CursorTheme {
        let path = match std::env::var_os("XCURSOR_PATH") {
            Some(path) => std::env::split_paths(&path).collect(),
            None => {
                let mut path = Vec::new();
                if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                    path.push(home.join(".local/share/icons"));
                    path.push(home.join(".icons"));
                }
                path.extend(["/usr/share/icons", "/usr/share/pixmaps"].map(PathBuf::from));
                path
            }
        };
        let name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
        let size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|size| size.parse().ok())
            .unwrap_or(24);
        CursorTheme::new(path, &name, size)
    }

    /// No theme: every shape is the compositor's own pointer.
    pub(crate) fn none() -> CursorTheme {
        CursorTheme::new(Vec::new(), "default", 24)
    }

    /// A shape's image: the theme's, by any of its names, or else the
    /// arrow's. None if the theme has neither.
    #[cfg(test)]
    pub(crate) fn shape(&mut self, shape: u32) -> Option<Rc<CursorImage>> {
        self.shape_at_scale(shape, SCALE_ONE)
    }

    /// A shape's image at an output scale in 120ths.
    #[cfg(test)]
    pub(crate) fn shape_at_scale(&mut self, shape: u32, scale_120: u32) -> Option<Rc<CursorImage>> {
        self.load_at_scale(shape, scale_120);
        self.image_at_scale(shape, scale_120)
    }

    /// A shape's image as loaded at scale 1, or else the arrow's, without
    /// reading a file: for drawing, once [`CursorTheme::load_at_scale`] has
    /// read it.
    pub(crate) fn image(&self, shape: u32) -> Option<Rc<CursorImage>> {
        self.image_at_scale(shape, SCALE_ONE)
    }

    /// A shape's image as loaded at `scale_120`, or else the arrow's, without
    /// reading a file.
    pub(crate) fn image_at_scale(&self, shape: u32, scale_120: u32) -> Option<Rc<CursorImage>> {
        let loaded = |shape| self.loaded.get(&(shape, scale_120)).cloned().flatten();
        loaded(shape).or_else(|| loaded(DEFAULT_SHAPE))
    }

    /// A shape's image at `scale_120`, or the scaled white square where the
    /// theme has neither it nor the arrow.
    pub(crate) fn image_or_square_at_scale(&self, shape: u32, scale_120: u32) -> Rc<CursorImage> {
        self.image_at_scale(shape, scale_120)
            .unwrap_or_else(|| self.square_at_scale(scale_120))
    }

    fn square_at_scale(&self, scale_120: u32) -> Rc<CursorImage> {
        self.squares
            .get(&scale_120)
            .cloned()
            .unwrap_or_else(|| Rc::new(fallback_square(scale_120)))
    }

    fn ensure_square(&mut self, scale_120: u32) {
        self.squares
            .entry(scale_120)
            .or_insert_with(|| Rc::new(fallback_square(scale_120)));
    }

    /// Reads a shape's image, and the arrow's, at `scale_120` if they have
    /// not been.
    pub(crate) fn load_at_scale(&mut self, shape: u32, scale_120: u32) {
        self.ensure_square(scale_120);
        self.read_shape(DEFAULT_SHAPE, scale_120);
        self.read_shape(shape, scale_120);
    }

    /// Reads the arrow and every previously requested shape at `scale_120` if
    /// they have not been.
    pub(crate) fn load_scale(&mut self, scale_120: u32) {
        self.ensure_square(scale_120);
        let mut shapes: Vec<u32> = self.loaded.keys().map(|(shape, _)| *shape).collect();
        use fulcrum_wire::protocol::cursor_shape_v1::wp_cursor_shape_device_v1::shape;
        shapes.extend([
            DEFAULT_SHAPE,
            shape::NS_RESIZE,
            shape::EW_RESIZE,
            shape::NWSE_RESIZE,
            shape::NESW_RESIZE,
            shape::POINTER,
            shape::PROGRESS,
        ]);
        shapes.sort_unstable();
        shapes.dedup();
        for shape in shapes {
            self.read_shape(shape, scale_120);
        }
    }

    /// Drops cached cursor images and fallback squares for scales not in
    /// `active_scales`, keeping scale 1 so previously requested shapes stay known.
    pub(crate) fn retain_scales(&mut self, active_scales: &[u32]) {
        self.loaded
            .retain(|(_, scale), _| *scale == SCALE_ONE || active_scales.contains(scale));
        self.squares
            .retain(|scale, _| *scale == SCALE_ONE || active_scales.contains(scale));
    }

    fn read_shape(&mut self, shape: u32, scale_120: u32) -> Option<Rc<CursorImage>> {
        if let Some(loaded) = self.loaded.get(&(shape, scale_120)) {
            return loaded.clone();
        }
        let found = match &self.source {
            Source::System(files) => files.image(shape, scale_120),
            Source::Bundled(style) => Some(Rc::new(style.image(shape, scale_120))),
        };
        self.loaded.insert((shape, scale_120), found.clone());
        found
    }
}

impl Files {
    fn image(&self, shape: u32, scale_120: u32) -> Option<Rc<CursorImage>> {
        let target = scale_size(self.size, scale_120);
        names_of(shape)
            .iter()
            .find_map(|name| self.find(&self.name, name, target, &mut Vec::new()))
            .map(|(nominal, image)| {
                if nominal != target {
                    Rc::new(scale_cursor(&image, target, nominal))
                } else {
                    Rc::new(image)
                }
            })
            .filter(|cursor| cursor.image.pixels.iter().any(|pixel| pixel >> 24 >= 128))
            .or_else(|| resize_arrow(shape, target))
    }

    /// A cursor in a theme or a theme it inherits.
    fn find(&self, theme: &str, cursor: &str, size: u32, seen: &mut Vec<String>) -> Option<(u32, CursorImage)> {
        if seen.len() >= MAX_DEPTH || seen.iter().any(|seen| seen == theme) || !plain(theme) || !plain(cursor) {
            return None;
        }
        seen.push(theme.to_owned());
        for dir in &self.path {
            if let Some(image) =
                read(&dir.join(theme).join("cursors").join(cursor)).and_then(|bytes| parse_entry(&bytes, size))
            {
                return Some(image);
            }
        }
        self.inherits(theme)
            .into_iter()
            .find_map(|parent| self.find(&parent, cursor, size, seen))
    }

    /// The themes a theme inherits, as the first `index.theme` found says.
    fn inherits(&self, theme: &str) -> Vec<String> {
        let Some(index) = self
            .path
            .iter()
            .find_map(|dir| read(&dir.join(theme).join("index.theme")))
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&index)
            .lines()
            .find_map(|line| line.trim().strip_prefix("Inherits"))
            .and_then(|rest| rest.trim_start().strip_prefix('='))
            .map_or_default(|list| {
                list.split([',', ';'])
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
    }
}

/// A name that is one path component, and no way out of its directory.
fn plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// A file's bytes, if it is no larger than a cursor file may be.
fn read(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// An XCursor file of one image per nominal size: each image of one colour,
/// `size` square, with its hotspot at the middle. For the tests.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn file_for_tests(images: &[(u32, u32)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let header = 16u32;
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&header.to_le_bytes());
    bytes.extend_from_slice(&0x1_0000u32.to_le_bytes());
    bytes.extend_from_slice(&(images.len() as u32).to_le_bytes());
    let mut position = header + 12 * images.len() as u32;
    for (size, _) in images {
        bytes.extend_from_slice(&IMAGE_TYPE.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&position.to_le_bytes());
        position += 36 + size * size * 4;
    }
    for (size, argb) in images {
        for word in [36, IMAGE_TYPE, *size, 1, *size, *size, size / 2, size / 2, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        for _ in 0..size * size {
            bytes.extend_from_slice(&argb.to_le_bytes());
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_nearest_the_size_asked_for_is_taken() {
        let file = file_for_tests(&[(16, 0xff00_00ff), (24, 0xff00_ff00), (48, 0xffff_0000)]);
        let cursor = parse(&file, 32).unwrap();
        assert_eq!((cursor.image.width, cursor.image.height), (24, 24));
        assert_eq!(cursor.image.pixels[0], 0xff00_ff00);
        assert_eq!(cursor.hotspot, (12, 12));
        assert_eq!(parse(&file, 40).unwrap().image.width, 48);
    }

    #[test]
    fn what_is_not_a_cursor_file_is_none_and_never_a_panic() {
        let file = file_for_tests(&[(24, 0xffff_ffff)]);
        assert!(parse(b"not a cursor", 24).is_none());
        for length in 0..file.len() {
            assert!(parse(&file[..length], 24).is_none(), "a file cut at {length}");
        }
        let mut huge = file.clone();
        let at = 16 + 12 + 16;
        huge[at..at + 4].copy_from_slice(&100_000u32.to_le_bytes());
        assert!(parse(&huge, 24).is_none());
        let mut seed = 7u32;
        for _ in 0..2000 {
            let mut broken = file.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let at = (seed as usize) % broken.len();
                broken[at] = (seed >> 16) as u8;
            }
            let _ = parse(&broken, 24);
        }
    }

    fn theme_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fulcrum-xcursor-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn put(dir: &Path, theme: &str, cursor: &str, bytes: &[u8]) {
        let cursors = dir.join(theme).join("cursors");
        std::fs::create_dir_all(&cursors).unwrap();
        std::fs::write(cursors.join(cursor), bytes).unwrap();
    }

    #[test]
    fn a_shape_is_found_by_an_older_name_and_in_an_inherited_theme() {
        let dir = theme_dir("inherit");
        put(&dir, "Base", "xterm", &file_for_tests(&[(24, 0xff11_1111)]));
        put(&dir, "Base", "left_ptr", &file_for_tests(&[(24, 0xff22_2222)]));
        std::fs::create_dir_all(dir.join("Mine")).unwrap();
        std::fs::write(dir.join("Mine/index.theme"), "[Icon Theme]\nInherits=Missing, Base\n").unwrap();
        let mut theme = CursorTheme::new(vec![dir.clone()], "Mine", 24);

        let text = theme.shape(9).unwrap();
        assert_eq!(text.image.pixels[0], 0xff11_1111, "text is xterm");
        let unknown = theme.shape(33).unwrap();
        assert_eq!(
            unknown.image.pixels[0], 0xff22_2222,
            "a shape the theme lacks is the arrow"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_systems_arrow_loads_where_it_has_a_theme() {
        let Some(theme) = ["Adwaita", "default"]
            .into_iter()
            .find(|theme| Path::new("/usr/share/icons").join(theme).join("cursors").is_dir())
        else {
            fulcrum_sys::skip::skipped("no cursor theme");
            return;
        };
        let mut theme = CursorTheme::new(vec![PathBuf::from("/usr/share/icons")], theme, 24);
        let arrow = theme.shape(DEFAULT_SHAPE).expect("the arrow");
        assert!(arrow.image.width >= 16 && arrow.image.width <= 64, "{:?}", arrow.image);
        assert!(
            arrow.image.pixels.iter().any(|pixel| pixel >> 24 != 0),
            "an empty arrow"
        );
        assert!(theme.shape(9).is_some(), "text");
    }

    #[test]
    fn a_theme_that_inherits_itself_ends_and_a_missing_one_is_none() {
        let dir = theme_dir("loop");
        std::fs::create_dir_all(dir.join("A")).unwrap();
        std::fs::create_dir_all(dir.join("B")).unwrap();
        std::fs::write(dir.join("A/index.theme"), "Inherits=B\n").unwrap();
        std::fs::write(dir.join("B/index.theme"), "Inherits=A\n").unwrap();
        assert!(CursorTheme::new(vec![dir.clone()], "A", 24).shape(1).is_none());
        assert!(CursorTheme::new(vec![dir.clone()], "../etc", 24).shape(1).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_shape_at_a_scale_uses_the_themes_matching_size_when_available() {
        let dir = theme_dir("scaled-match");
        put(
            &dir,
            "Scaled",
            "default",
            &file_for_tests(&[(16, 0xff11_1111), (24, 0xff22_2222), (32, 0xff33_3333)]),
        );
        let mut theme = CursorTheme::new(vec![dir.clone()], "Scaled", 16);

        let one = theme.shape_at_scale(DEFAULT_SHAPE, SCALE_ONE).unwrap();
        assert_eq!((one.image.width, one.image.height), (16, 16));
        assert_eq!(one.image.pixels[0], 0xff11_1111);
        assert_eq!(one.hotspot, (8, 8));

        let one_and_half = theme.shape_at_scale(DEFAULT_SHAPE, 180).unwrap();
        assert_eq!((one_and_half.image.width, one_and_half.image.height), (24, 24));
        assert_eq!(one_and_half.image.pixels[0], 0xff22_2222);
        assert_eq!(one_and_half.hotspot, (12, 12));
        assert!(Rc::ptr_eq(
            &one_and_half,
            &theme.image_at_scale(DEFAULT_SHAPE, 180).unwrap()
        ));

        let two = theme.shape_at_scale(DEFAULT_SHAPE, 240).unwrap();
        assert_eq!((two.image.width, two.image.height), (32, 32));
        assert_eq!(two.image.pixels[0], 0xff33_3333);
        assert_eq!(two.hotspot, (16, 16));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_shape_at_a_scale_scales_the_nearest_image_and_hotspot_when_that_size_is_missing() {
        let dir = theme_dir("scaled-fallback");
        put(&dir, "Single", "default", &file_for_tests(&[(16, 0xff11_2233)]));
        put(
            &dir,
            "Multi",
            "default",
            &file_for_tests(&[(24, 0xff11_1111), (32, 0xff22_2222), (48, 0xff33_3333)]),
        );

        let mut single = CursorTheme::new(vec![dir.clone()], "Single", 16);
        let one_and_half = single.shape_at_scale(DEFAULT_SHAPE, 180).unwrap();
        assert_eq!((one_and_half.image.width, one_and_half.image.height), (24, 24));
        assert_eq!(one_and_half.image.pixels[0], 0xff11_2233);
        assert_eq!(one_and_half.hotspot, (12, 12));
        let quarter = single.shape_at_scale(DEFAULT_SHAPE, 150).unwrap();
        assert_eq!((quarter.image.width, quarter.image.height), (20, 20));
        assert_eq!(quarter.hotspot, (10, 10));

        let mut multi = CursorTheme::new(vec![dir.clone()], "Multi", 24);
        let scaled = multi.shape_at_scale(DEFAULT_SHAPE, 180).unwrap();
        assert_eq!((scaled.image.width, scaled.image.height), (36, 36));
        assert_eq!(scaled.image.pixels[0], 0xff22_2222);
        assert_eq!(scaled.hotspot, (18, 18));

        let uneven = CursorImage {
            image: Image {
                width: 24,
                height: 24,
                pixels: vec![0xff44_5566; 24 * 24],
            },
            hotspot: (3, 1),
        };
        let uneven_scaled = scale_cursor(&uneven, 36, 24);
        assert_eq!((uneven_scaled.image.width, uneven_scaled.image.height), (36, 36));
        assert_eq!(uneven_scaled.hotspot, (5, 2));

        put(&dir, "Only32", "default", &file_for_tests(&[(32, 0xff55_6677)]));
        let mut only_32 = CursorTheme::new(vec![dir.clone()], "Only32", 24);
        let at_one = only_32.shape_at_scale(DEFAULT_SHAPE, SCALE_ONE).unwrap();
        let at_quarter = only_32.shape_at_scale(DEFAULT_SHAPE, 150).unwrap();
        let at_half = only_32.shape_at_scale(DEFAULT_SHAPE, 180).unwrap();
        assert_eq!((at_one.image.width, at_one.image.height), (24, 24));
        assert_eq!(at_one.hotspot, (12, 12));
        assert_eq!((at_quarter.image.width, at_quarter.image.height), (30, 30));
        assert_eq!(at_quarter.hotspot, (15, 15));
        assert_eq!((at_half.image.width, at_half.image.height), (36, 36));
        assert_eq!(at_half.hotspot, (18, 18));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_upload_fallback_has_two_contrasting_inks_and_covers_the_hotspot_within_the_damage() {
        use crate::geometry::Rect;
        let mut theme = CursorTheme::bundled(CursorStyle::default());
        for shape in [1, 4, 9, 13, 32] {
            for scale in (120..=360).step_by(30) {
                let cursor = theme.shape_at_scale(shape, scale).unwrap();
                let area = Rect::new(-3, -1, cursor.image.width, cursor.image.height);
                let [(rim, dark), (body, light)] = cursor.fallback(area);
                assert_eq!(rim.intersection(&area), rim);
                assert!(rim.contains(area.x + cursor.hotspot.0, area.y + cursor.hotspot.1));
                assert_eq!(rim.intersection(&body), body);
                assert!(body.width > 0 && body.width < rim.width);
                assert!(dark < light);
            }
        }
    }

    #[test]
    fn fallback_square_scales_with_output_scale_and_stays_cached() {
        let mut theme = CursorTheme::none();
        theme.load_scale(180);
        let one = theme.image_or_square_at_scale(DEFAULT_SHAPE, SCALE_ONE);
        assert_eq!((one.image.width, one.image.height), (POINTER_SIZE, POINTER_SIZE));
        assert_eq!(one.hotspot, (0, 0));

        let one_and_half = theme.image_or_square_at_scale(DEFAULT_SHAPE, 180);
        assert_eq!((one_and_half.image.width, one_and_half.image.height), (18, 18));
        assert_eq!(one_and_half.image.pixels[0], POINTER_COLOUR);
        assert_eq!(one_and_half.hotspot, (0, 0));
        assert!(Rc::ptr_eq(
            &one_and_half,
            &theme.image_or_square_at_scale(DEFAULT_SHAPE, 180)
        ));
    }

    #[test]
    fn retain_scales_drops_stale_entries_and_keeps_active_scales() {
        let mut theme = CursorTheme::bundled(CursorStyle::default());
        for scale in (120..=360).step_by(6) {
            theme.load_scale(scale);
        }
        assert!(theme.loaded.keys().any(|(_, s)| *s == 126));
        assert!(theme.loaded.keys().any(|(_, s)| *s == 240));
        theme.retain_scales(&[120, 186]);
        assert!(theme.loaded.keys().all(|(_, s)| *s == 120 || *s == 186));
        assert!(theme.squares.keys().all(|s| *s == 120 || *s == 186));
        assert!(theme.image_at_scale(DEFAULT_SHAPE, 186).is_some());
        assert!(theme.image_at_scale(DEFAULT_SHAPE, 126).is_none());
    }
}
