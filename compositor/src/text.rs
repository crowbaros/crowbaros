//! Trusted text shaping and rasterization for Fulcrum's self-rendered asks.
//!
//! Uses `cosmic-text` without `fontconfig` (pure Rust: `rustybuzz` + `swash` +
//! `unicode-bidi` + `unicode-linebreak`) and loads fonts strictly from fixed,
//! root-owned, non-group/world-writable system paths. It never calls
//! `load_system_fonts()`, never consults Fontconfig or `$HOME`, and never
//! reads a client's buffer.

use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight, Wrap, fontdb,
};
use rustix::fs::{CWD, FileType, Mode, OFlags, fstat, openat};

use crate::{geometry::Rect, image::Image, log};

/// Upper bound on any single system font file Fulcrum will read (16 MiB).
pub(crate) const MAX_FONT_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Base's CrowbarOS UI and technical fonts, installed `0644 root:root` by
/// `base/host/image.sh`.
const CROWBAROS_FONTS: &[&str] = &[
    "/usr/share/fonts/crowbaros/Manrope-Regular.ttf",
    "/usr/share/fonts/crowbaros/Manrope-SemiBold.ttf",
    "/usr/share/fonts/crowbaros/Manrope-Bold.ttf",
    "/usr/share/fonts/crowbaros/IBMPlexMono-Regular.ttf",
];

/// Base's DejaVu fallback fonts (`dejavu-fonts-ttf`), supplying wide Unicode
/// coverage for non-Latin scripts and symbols in command arguments.
const VOID_DEJAVU_FONTS: &[&str] = &[
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf",
];

/// Debian/Ubuntu DejaVu fallback paths (used on development hosts and CI when
/// `/usr/share/fonts/TTF/` is absent; still strictly verified root-owned).
const DEBIAN_DEJAVU_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
];

/// Last-resort standard Linux system fonts for non-Base development hosts that
/// have neither CrowbarOS fonts nor DejaVu installed. Never consulted on Base;
/// every file still passes the strict root-ownership check.
const HOST_FALLBACK_FONTS: &[(&str, bool, &str)] = &[
    ("/usr/share/fonts/noto/NotoSans-Regular.ttf", false, "Noto Sans"),
    ("/usr/share/fonts/noto/NotoSans-Bold.ttf", false, "Noto Sans"),
    ("/usr/share/fonts/noto/NotoSansMono-Regular.ttf", true, "Noto Sans Mono"),
    (
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        false,
        "Liberation Sans",
    ),
    (
        "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
        true,
        "Liberation Mono",
    ),
    (
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        false,
        "Adwaita Sans",
    ),
    ("/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf", true, "Adwaita Mono"),
    ("/usr/share/fonts/Adwaita/AdwaitaMono-Bold.ttf", true, "Adwaita Mono"),
];

/// Forbidden top-level prefixes that must never supply trusted fonts.
const FORBIDDEN_PREFIXES: &[&str] = &["/home", "/tmp", "/var/tmp", "/run/user"];

/// Verified system font database and glyph rasterizer cache for asks.
pub(crate) struct TrustedFonts {
    font_system: FontSystem,
    cache: SwashCache,
    loaded_paths: Vec<PathBuf>,
    sans_family: Option<&'static str>,
    mono_family: Option<&'static str>,
}

/// A shaped paragraph ready for measurement and clipped rasterization.
pub(crate) struct ShapedText {
    buffer: Buffer,
    pub(crate) height: i32,
    pub(crate) width: i32,
}

impl ShapedText {
    /// The text that was shaped.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn text(&self) -> String {
        self.buffer
            .lines
            .iter()
            .map(cosmic_text::BufferLine::text)
            .collect::<Vec<_>>()
            .join("\n")
            .replace(KEEP_TOGETHER, "")
    }
}

/// Opens a font file only if every directory from `/` down to the file and the
/// file itself are owned by UID 0, writable by neither group nor others, not a
/// symlink, and bounded by [`MAX_FONT_FILE_BYTES`].
pub(crate) fn load_root_owned_font(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err(format!("{}: font path must be absolute", path.display()));
    }
    for prefix in FORBIDDEN_PREFIXES {
        if path.starts_with(prefix) {
            return Err(format!("{}: font path lies in a forbidden prefix", path.display()));
        }
    }

    let mut segments = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => segments.push(part),
            Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(format!("{}: font path must be canonical", path.display()));
            }
        }
    }
    let Some((file_name, dir_segments)) = segments.split_last() else {
        return Err(format!("{}: font path has no filename", path.display()));
    };

    let mut dir_fd = openat(
        CWD,
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("/: {e}"))?;
    verify_root_dir(&dir_fd, Path::new("/"))?;

    let mut walked = PathBuf::from("/");
    for segment in dir_segments {
        walked.push(segment);
        let next = openat(
            &dir_fd,
            *segment,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("{}: {e}", walked.display()))?;
        verify_root_dir(&next, &walked)?;
        dir_fd = next;
    }

    let file_fd = openat(
        &dir_fd,
        *file_name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;

    let stat = fstat(&file_fd).map_err(|e| format!("{}: fstat failed: {e}", path.display()))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if stat.st_uid != 0 {
        return Err(format!(
            "{}: owned by uid {}, must be root (0)",
            path.display(),
            stat.st_uid
        ));
    }
    if (stat.st_mode & 0o022) != 0 {
        return Err(format!(
            "{}: writable by group or others (mode {:o})",
            path.display(),
            stat.st_mode & 0o777
        ));
    }
    if stat.st_size <= 0 || (stat.st_size as u64) > MAX_FONT_FILE_BYTES {
        return Err(format!(
            "{}: size {} outside 1..={MAX_FONT_FILE_BYTES}",
            path.display(),
            stat.st_size
        ));
    }

    let mut file = File::from(file_fd);
    let mut bytes = Vec::with_capacity((stat.st_size as usize).min(2 * 1024 * 1024));
    file.by_ref()
        .take(MAX_FONT_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: read failed: {e}", path.display()))?;
    if bytes.is_empty() || (bytes.len() as u64) > MAX_FONT_FILE_BYTES {
        return Err(format!("{}: read length outside bounds", path.display()));
    }
    Ok(bytes)
}

fn verify_root_dir(fd: &rustix::fd::OwnedFd, path: &Path) -> Result<(), String> {
    let stat = fstat(fd).map_err(|e| format!("{}: fstat failed: {e}", path.display()))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return Err(format!("{}: not a directory", path.display()));
    }
    if stat.st_uid != 0 {
        return Err(format!(
            "{}: directory owned by uid {}, must be root (0)",
            path.display(),
            stat.st_uid
        ));
    }
    if (stat.st_mode & 0o022) != 0 {
        return Err(format!(
            "{}: directory writable by group or others (mode {:o})",
            path.display(),
            stat.st_mode & 0o777
        ));
    }
    Ok(())
}

/// What Fulcrum sets after a character a line may otherwise break after, so
/// a line of machine text breaks at its spaces and slashes first. A word on
/// the card never holds it: [`sanitize_for_ask`] escapes it.
pub(crate) const KEEP_TOGETHER: char = '\u{2060}';

/// `text`, escaped, set to wrap at its spaces: each run between spaces of
/// no more than `line_chars` characters, a line of monospace, is kept
/// whole, and a longer one wraps where it must, at a `/` rather than at a
/// `-`.
pub(crate) fn machine_text(text: &str, line_chars: usize) -> String {
    let text = sanitize_for_ask(text);
    let mut out = String::with_capacity(text.len() * 2);
    for (index, token) in text.split(' ').enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let whole = token.chars().count() <= line_chars;
        let mut chars = token.chars().peekable();
        while let Some(ch) = chars.next() {
            out.push(ch);
            if chars.peek().is_some() && (whole || ch == '-') {
                out.push(KEEP_TOGETHER);
            }
        }
    }
    out
}

/// Escapes control characters, line breaks and tabs among them, Unicode
/// bidirectional controls, line and paragraph separators, every space but
/// the plain one, which would look like it, and every
/// character Unicode says draws nothing (its default-ignorable code points:
/// soft hyphen, zero-width, joiner, filler, variation selector, and tag
/// characters among them), and those the card's fonts hold no picture for,
/// the blank braille pattern and the annotation characters, so a word
/// cannot hide text, reorder it, or forge a line, a row, or a title in an
/// ask card: each word is drawn in its own slot, on lines of its own.
pub(crate) fn sanitize_for_ask(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            c if (c as u32) < 0x20
                || c == '\u{7f}'
                || (0x80..=0x9f).contains(&(c as u32))
                || matches!(
                    c,
                    '\u{00A0}'
                        | '\u{00AD}'
                        | '\u{034F}'
                        | '\u{061C}'
                        | '\u{115F}'..='\u{1160}'
                        | '\u{17B4}'..='\u{17B5}'
                        | '\u{1680}'
                        | '\u{180B}'..='\u{180F}'
                        | '\u{2000}'..='\u{200F}'
                        | '\u{2028}'..='\u{202F}'
                        | '\u{205F}'..='\u{206F}'
                        | '\u{2800}'
                        | '\u{3000}'
                        | '\u{3164}'
                        | '\u{FE00}'..='\u{FE0F}'
                        | '\u{FEFF}'
                        | '\u{FFA0}'
                        | '\u{FFF0}'..='\u{FFFC}'
                        | '\u{1BCA0}'..='\u{1BCA3}'
                        | '\u{1D173}'..='\u{1D17A}'
                        | '\u{E0000}'..='\u{E0FFF}'
                ) =>
            {
                use std::fmt::Write;
                let _ = write!(out, "\\u{{{:04X}}}", c as u32);
            }
            other => out.push(other),
        }
    }
    out
}

impl TrustedFonts {
    /// Loads the system-owned font set.
    pub(crate) fn load_system() -> Self {
        let mut db = fontdb::Database::new();
        let mut loaded_paths = Vec::new();
        let mut has_manrope = false;
        let mut has_plex_mono = false;
        let mut has_dejavu_sans = false;
        let mut has_dejavu_mono = false;

        let mut try_load = |path_str: &str| -> bool {
            let path = Path::new(path_str);
            match load_root_owned_font(path) {
                Ok(bytes) => {
                    let before = db.faces().count();
                    db.load_font_data(bytes);
                    if db.faces().count() > before {
                        loaded_paths.push(path.to_path_buf());
                        true
                    } else {
                        log::warning!("ignored unreadable system font {}", path.display());
                        false
                    }
                }
                Err(reason) => {
                    // Log refusals only when the path exists to explain fallback or missing ask text.
                    if path.exists() {
                        log::warning!("refused a system font for asks: {reason}");
                    }
                    false
                }
            }
        };

        for path in CROWBAROS_FONTS {
            if try_load(path) {
                if path.contains("Manrope") {
                    has_manrope = true;
                } else if path.contains("IBMPlexMono") {
                    has_plex_mono = true;
                }
            }
        }

        let mut loaded_void_dejavu = false;
        for path in VOID_DEJAVU_FONTS {
            if try_load(path) {
                loaded_void_dejavu = true;
                if path.contains("DejaVuSansMono") {
                    has_dejavu_mono = true;
                } else {
                    has_dejavu_sans = true;
                }
            }
        }

        if !loaded_void_dejavu {
            for path in DEBIAN_DEJAVU_FONTS {
                if try_load(path) {
                    if path.contains("DejaVuSansMono") {
                        has_dejavu_mono = true;
                    } else {
                        has_dejavu_sans = true;
                    }
                }
            }
        }

        let mut fallback_sans: Option<&'static str> = None;
        let mut fallback_mono: Option<&'static str> = None;
        if !(has_manrope || has_plex_mono || has_dejavu_sans || has_dejavu_mono) {
            for &(path, is_mono, family) in HOST_FALLBACK_FONTS {
                if try_load(path) {
                    if is_mono {
                        fallback_mono.get_or_insert(family);
                    } else {
                        fallback_sans.get_or_insert(family);
                    }
                }
            }
        }

        let sans_family = if has_manrope {
            Some("Manrope")
        } else if has_dejavu_sans {
            Some("DejaVu Sans")
        } else {
            fallback_sans
        };
        let mono_family = if has_plex_mono {
            Some("IBM Plex Mono")
        } else if has_dejavu_mono {
            Some("DejaVu Sans Mono")
        } else {
            fallback_mono.or(sans_family)
        };

        if let Some(sans) = sans_family {
            db.set_sans_serif_family(sans);
        }
        if let Some(mono) = mono_family {
            db.set_monospace_family(mono);
        }

        if loaded_paths.is_empty() {
            log::warning!("no root-owned system fonts were found for ask rendering");
        } else {
            log::info!(
                "loaded {} root-owned system fonts for asks (sans={:?}, mono={:?})",
                loaded_paths.len(),
                sans_family,
                mono_family
            );
        }

        let font_system = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        Self {
            font_system,
            cache: SwashCache::new(),
            loaded_paths,
            sans_family,
            mono_family,
        }
    }

    /// No font at all, as on a machine where none passed the check.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn none() -> Self {
        Self {
            font_system: FontSystem::new_with_locale_and_db("en-US".to_string(), fontdb::Database::new()),
            cache: SwashCache::new(),
            loaded_paths: Vec::new(),
            sans_family: None,
            mono_family: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn loaded_paths(&self) -> &[PathBuf] {
        &self.loaded_paths
    }

    /// Whether any font passed the check. With none, Fulcrum refuses every ask.
    pub(crate) fn has_fonts(&self) -> bool {
        !self.loaded_paths.is_empty()
    }

    /// Shapes `text` into wrapped lines bounded horizontally by `max_width`
    /// (in physical pixels) and unbounded vertically so the caller knows the
    /// exact scrollable content height.
    pub(crate) fn shape(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        mono: bool,
        weight: Weight,
    ) -> ShapedText {
        self.shape_spans(&[(text, mono)], font_size, line_height, max_width, weight)
    }

    /// Shapes runs of text one after another as one paragraph, each in
    /// monospace or not, wrapped as `shape` wraps.
    pub(crate) fn shape_spans(
        &mut self,
        spans: &[(&str, bool)],
        font_size: f32,
        line_height: f32,
        max_width: f32,
        weight: Weight,
    ) -> ShapedText {
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buffer.set_wrap(&mut self.font_system, Wrap::WordOrGlyph);
        buffer.set_size(&mut self.font_system, Some(max_width.max(1.0)), None);
        let mono = self.mono_family.map_or(Family::Monospace, Family::Name);
        let sans = self.sans_family.map_or(Family::SansSerif, Family::Name);
        let attrs = |is_mono: bool| {
            if is_mono {
                Attrs::new().family(mono).weight(Weight::NORMAL)
            } else {
                Attrs::new().family(sans).weight(weight)
            }
        };
        buffer.set_rich_text(
            &mut self.font_system,
            spans.iter().map(|(text, is_mono)| (*text, attrs(*is_mono))),
            &attrs(false),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);

        let mut max_bottom = 0.0f32;
        let mut max_right = 0.0f32;
        for run in buffer.layout_runs() {
            let bottom = run.line_top + run.line_height;
            if bottom > max_bottom {
                max_bottom = bottom;
            }
            if run.line_w > max_right {
                max_right = run.line_w;
            }
        }
        ShapedText {
            buffer,
            height: max_bottom.ceil() as i32,
            width: max_right.ceil() as i32,
        }
    }

    /// Draws `shaped` into `image` at `origin` (shifted up by `scroll_y`),
    /// clipped strictly to `clip`, in `colour`: ARGB with straight colour
    /// channels, which the glyph's coverage then scales.
    pub(crate) fn draw(
        &mut self,
        image: &mut Image,
        shaped: &ShapedText,
        origin: (i32, i32),
        clip: Rect,
        scroll_y: i32,
        colour: u32,
    ) {
        let clip = clip.intersection(&Rect::new(0, 0, image.width, image.height));
        if clip.is_empty() {
            return;
        }
        let clip_x0 = clip.x;
        let clip_y0 = clip.y;
        let clip_x1 = clip.x.saturating_add(clip.width);
        let clip_y1 = clip.y.saturating_add(clip.height);

        let base_a = (colour >> 24) & 0xff;
        let base_r = (colour >> 16) & 0xff;
        let base_g = (colour >> 8) & 0xff;
        let base_b = colour & 0xff;

        for run in shaped.buffer.layout_runs() {
            let line_top = origin.1.saturating_sub(scroll_y).saturating_add(run.line_top as i32);
            let line_bottom = line_top.saturating_add(run.line_height.ceil() as i32);
            if line_bottom < clip_y0 || line_top > clip_y1 {
                continue;
            }
            let baseline_y = origin.1 as f32 - scroll_y as f32 + run.line_y;
            for glyph in run.glyphs {
                let physical = glyph.physical((origin.0 as f32, baseline_y), 1.0);
                let Some(swash_img) = self.cache.get_image(&mut self.font_system, physical.cache_key) else {
                    continue;
                };
                let gx = physical.x.saturating_add(swash_img.placement.left);
                let gy = physical.y.saturating_sub(swash_img.placement.top);
                let gw = swash_img.placement.width as i32;
                let gh = swash_img.placement.height as i32;
                if gw <= 0 || gh <= 0 {
                    continue;
                }
                match swash_img.content {
                    SwashContent::Mask => {
                        for row in 0..gh {
                            let py = gy.saturating_add(row);
                            if py < clip_y0 || py >= clip_y1 {
                                continue;
                            }
                            let dst_row = py as usize * image.width as usize;
                            let src_row = row as usize * gw as usize;
                            for col in 0..gw {
                                let px = gx.saturating_add(col);
                                if px < clip_x0 || px >= clip_x1 {
                                    continue;
                                }
                                let mask = u32::from(swash_img.data[src_row + col as usize]);
                                if mask == 0 {
                                    continue;
                                }
                                let alpha = (base_a * mask + 127) / 255;
                                if alpha == 0 {
                                    continue;
                                }
                                let src = premul_argb(alpha, base_r, base_g, base_b);
                                let dst = &mut image.pixels[dst_row + px as usize];
                                *dst = blend_over(src, *dst);
                            }
                        }
                    }
                    SwashContent::Color => {
                        for row in 0..gh {
                            let py = gy.saturating_add(row);
                            if py < clip_y0 || py >= clip_y1 {
                                continue;
                            }
                            let dst_row = py as usize * image.width as usize;
                            let src_row = row as usize * gw as usize * 4;
                            for col in 0..gw {
                                let px = gx.saturating_add(col);
                                if px < clip_x0 || px >= clip_x1 {
                                    continue;
                                }
                                let i = src_row + col as usize * 4;
                                let r = u32::from(swash_img.data[i]);
                                let g = u32::from(swash_img.data[i + 1]);
                                let b = u32::from(swash_img.data[i + 2]);
                                let a = u32::from(swash_img.data[i + 3]);
                                if a == 0 {
                                    continue;
                                }
                                let src = premul_argb(a, r, g, b);
                                let dst = &mut image.pixels[dst_row + px as usize];
                                *dst = blend_over(src, *dst);
                            }
                        }
                    }
                    SwashContent::SubpixelMask => {}
                }
            }
        }
    }
}

#[inline]
fn premul_argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    let pr = (r * a + 127) / 255;
    let pg = (g * a + 127) / 255;
    let pb = (b * a + 127) / 255;
    (a << 24) | (pr << 16) | (pg << 8) | pb
}

#[inline]
fn blend_over(source: u32, destination: u32) -> u32 {
    let inverse = 255 - (source >> 24);
    if inverse == 0 {
        return source;
    }
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let s = (source >> shift) & 0xff;
        let d = (destination >> shift) & 0xff;
        let value = (s + (d * inverse + 127) / 255).min(255);
        out |= value << shift;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_text_keeps_a_run_that_fits_a_line_whole_and_lets_a_longer_one_wrap_at_a_slash() {
        let kept = machine_text("ls /var/cache/xbps -y", 16);
        assert_eq!(kept.replace(KEEP_TOGETHER, ""), "ls /var/cache/xbps -y");
        for token in kept.split(' ') {
            let chars: Vec<char> = token.chars().filter(|&ch| ch != KEEP_TOGETHER).collect();
            assert_eq!(
                token.matches(KEEP_TOGETHER).count(),
                chars.len() - 1,
                "{token:?} is not kept whole"
            );
        }
        let long = machine_text("/run/media/backup-disk", 8);
        assert_eq!(long, format!("/run/media/backup-{KEEP_TOGETHER}disk"));
    }
    use std::os::unix::fs::symlink;

    #[test]
    fn non_root_or_symlink_or_home_fonts_are_refused() {
        let dir = std::env::temp_dir().join(format!("fulcrum-font-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("fake.ttf");
        std::fs::write(&file, b"not a real font").unwrap();
        assert!(load_root_owned_font(&file).is_err());

        let link = dir.join("link.ttf");
        let _ = std::fs::remove_file(&link);
        symlink("/usr/share/fonts/TTF/DejaVuSans.ttf", &link).unwrap();
        assert!(load_root_owned_font(&link).is_err());

        assert!(load_root_owned_font(Path::new("/home/someone/.local/share/fonts/a.ttf")).is_err());
        assert!(load_root_owned_font(Path::new("relative/font.ttf")).is_err());
        assert!(load_root_owned_font(Path::new("/usr/share/fonts/../fonts/a.ttf")).is_err());

        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn sanitize_escapes_control_and_bidi_override_characters() {
        let input = "echo\t\"ok\"\nline\r\x1b[31m\u{202E}evil\u{2066}";
        let clean = sanitize_for_ask(input);
        assert_eq!(
            clean,
            "echo\\u{0009}\"ok\"\\u{000A}line\\u{000D}\\u{001B}[31m\\u{202E}evil\\u{2066}"
        );
        assert!(!clean.contains('\n') && !clean.contains('\t') && !clean.contains('\r'));
        assert!(clean.contains("\\u{001B}"));
        assert!(clean.contains("\\u{202E}"));
        assert!(clean.contains("\\u{2066}"));
        assert!(!clean.contains('\u{202E}'));
    }

    #[test]
    fn sanitize_escapes_separators_and_characters_that_draw_nothing() {
        let hidden = [
            '\u{00AD}',
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{2028}',
            '\u{2029}',
            '\u{2060}',
            '\u{FEFF}',
            '\u{E0041}',
            '\u{034F}',
            '\u{00A0}',
            '\u{1680}',
            '\u{2003}',
            '\u{202F}',
            '\u{205F}',
            '\u{3000}',
            '\u{115F}',
            '\u{17B4}',
            '\u{180E}',
            '\u{206A}',
            '\u{3164}',
            '\u{FE0F}',
            '\u{FFA0}',
            '\u{FFF0}',
            '\u{FFF9}',
            '\u{FFFC}',
            '\u{2800}',
            '\u{1BCA0}',
            '\u{1D173}',
            '\u{E0100}',
        ];
        for ch in hidden {
            let clean = sanitize_for_ask(&format!("rm{ch}-rf"));
            assert!(!clean.contains(ch), "U+{:04X} reached the card", ch as u32);
            assert_eq!(clean, format!("rm\\u{{{:04X}}}-rf", ch as u32));
        }
        assert_eq!(sanitize_for_ask("naïve パッケージ"), "naïve パッケージ");
    }

    #[test]
    fn system_fonts_load_and_rasterize_pixels() {
        let mut fonts = TrustedFonts::load_system();
        assert!(
            fonts.has_fonts(),
            "expected at least one root-owned system font on host"
        );
        for path in fonts.loaded_paths() {
            assert!(
                !path.starts_with("/home") && !path.starts_with("/tmp"),
                "loaded font from non-system path: {}",
                path.display()
            );
        }
        let shaped = fonts.shape("action: software install", 14.0, 20.0, 400.0, true, Weight::NORMAL);
        assert!(shaped.height > 0 && shaped.width > 0);
        let mut image = Image::new(400, 40);
        image.fill(Rect::new(0, 0, 400, 40), 0xff11_161c);
        fonts.draw(&mut image, &shaped, (8, 8), Rect::new(0, 0, 400, 40), 0, 0xfff5_fafc);
        let lit = image.pixels.iter().filter(|&&p| p != 0xff11_161c).count();
        assert!(lit > 50, "expected rasterized glyph pixels, got only {lit}");
    }
}
