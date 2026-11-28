// SPDX-License-Identifier: MIT
//! Image-header probing, decoded thumbnail pixel-budgeting, and safe text preview loading.

use super::entry::Entry;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata},
    io::{self, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The most pixels one image may have for Files to decode it for a preview: 40 MP, 160 MB decoded.
pub const PREVIEW_MAX_PIXELS: u64 = 40_000_000;
/// The longest side an image may have: a GPU texture is commonly no larger than this.
pub const PREVIEW_MAX_SIDE: u32 = 16_384;
/// The most pixels a pane's Grid thumbnails may hold decoded together: 64 MP, 256 MB.
pub const THUMBNAIL_BUDGET_PIXELS: u64 = 64_000_000;
/// How much of an image file Files reads to learn its size. Some decoders read all they are given.
const IMAGE_HEADER_BYTES: u64 = 256 << 10;

/// Whether an image of this size may be decoded for a preview.
pub fn fits_preview((width, height): (u32, u32)) -> bool {
    u64::from(width) * u64::from(height) <= PREVIEW_MAX_PIXELS
        && width <= PREVIEW_MAX_SIDE
        && height <= PREVIEW_MAX_SIDE
}

/// The width and height of a still image, from the start of its file alone, or `None` for anything
/// Files should not decode: an animation (GPUI decodes every frame of a GIF or animated WebP), a
/// size the header does not give early, or something that is not a regular file.
pub fn still_image_size(path: &Path) -> Option<(u32, u32)> {
    use image::ImageReader;
    // Opened without blocking and checked once open, so a pipe in a picture's place never blocks.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = Vec::new();
    let mut file = file.take(IMAGE_HEADER_BYTES);
    (&mut file).take(30).read_to_end(&mut head).ok()?;
    match riff_webp_first_chunk(&head) {
        _ if head.starts_with(b"GIF8") => return None,
        Some(WebPStart::Extended { animated: true, .. }) => return None,
        // Read straight from the header: the decoder would walk to chunks past what is read.
        Some(WebPStart::Extended { size, .. }) => return Some(size),
        Some(WebPStart::Simple) | None => {}
    }
    file.read_to_end(&mut head).ok()?;
    ImageReader::new(BufReader::new(io::Cursor::new(head)))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

#[derive(Debug, PartialEq)]
enum WebPStart {
    /// `VP8 ` or `VP8L`: a single still image, its size in the first chunk.
    Simple,
    /// `VP8X`: the canvas size and whether it is an animation, in the first chunk.
    Extended { size: (u32, u32), animated: bool },
}

/// The first chunk of a WebP file, from its first 30 bytes, or `None` if it is not WebP.
fn riff_webp_first_chunk(head: &[u8]) -> Option<WebPStart> {
    if head.len() < 16 || &head[0..4] != b"RIFF" || &head[8..12] != b"WEBP" {
        return None;
    }
    if &head[12..16] != b"VP8X" {
        return Some(WebPStart::Simple);
    }
    let field = |at: usize| {
        head.get(at..at + 3)
            .map(|b| 1 + u32::from_le_bytes([b[0], b[1], b[2], 0]))
    };
    Some(WebPStart::Extended {
        size: (field(24)?, field(27)?),
        animated: head.get(20)? & 0x02 != 0,
    })
}

/// Which file is at a path, and its state: device, inode, size, and modified and changed times. If
/// any differs, the file is not the one that was read, or it may read differently now (a change of
/// permissions moves the changed time).
pub type ImageFingerprint = (u64, u64, u64, Option<SystemTime>, i64, i64);

pub fn image_fingerprint(meta: &Metadata) -> ImageFingerprint {
    use std::os::unix::fs::MetadataExt;
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.modified().ok(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}

/// Result of probing one image file off the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageProbeOutcome {
    /// Metadata fingerprint matched the cached entry, so the header was not re-read.
    Unchanged(PathBuf),
    /// Metadata was new or changed; header was probed to `dims`.
    Probed {
        path: PathBuf,
        fingerprint: ImageFingerprint,
        dims: Option<(u32, u32)>,
    },
    /// File disappeared or could not be stat'd.
    Missing(PathBuf),
}

/// Stat `path` and probe its still-image header only if its fingerprint differs from `known`.
/// Intended to run on a background worker thread. Panics from malformed image headers are caught
/// and treated as unpreviewable so one bad file cannot abort a batch or lock the probe cache.
pub fn probe_image_with_fingerprint(path: &Path, known: Option<ImageFingerprint>) -> ImageProbeOutcome {
    let Ok(meta) = fs::metadata(path) else {
        return ImageProbeOutcome::Missing(path.to_path_buf());
    };
    let fingerprint = image_fingerprint(&meta);
    if known == Some(fingerprint) {
        return ImageProbeOutcome::Unchanged(path.to_path_buf());
    }
    let dims = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| still_image_size(path)))
        .ok()
        .flatten();
    ImageProbeOutcome::Probed {
        path: path.to_path_buf(),
        fingerprint,
        dims,
    }
}

/// Image sizes read from file headers, by path, each with the file's size and time at the read.
#[derive(Default)]
pub struct ImageSizes {
    read: HashMap<PathBuf, (ImageFingerprint, Option<(u32, u32)>)>,
    /// How many paths may be cached before the next trim: at least `LIMIT`.
    room: usize,
}

impl ImageSizes {
    /// Past this many paths, the cache keeps only what is still listed.
    pub const LIMIT: usize = 4_096;

    /// Pure in-memory lookup of the last probed dimensions for `path`, with no disk I/O.
    pub fn cached(&self, path: &Path) -> Option<Option<(u32, u32)>> {
        self.read.get(path).map(|(_, dims)| *dims)
    }

    /// Pure in-memory lookup of the last recorded fingerprint for `path`.
    pub fn fingerprint(&self, path: &Path) -> Option<ImageFingerprint> {
        self.read.get(path).map(|(fp, _)| *fp)
    }

    /// Record a probed image size and fingerprint. Returns `true` if a previously cached entry for
    /// `path` had a different fingerprint (so any decoded GPU image is stale).
    pub fn record(
        &mut self,
        path: PathBuf,
        fingerprint: ImageFingerprint,
        dims: Option<(u32, u32)>,
        listed: impl FnOnce() -> HashSet<PathBuf>,
    ) -> bool {
        let changed = match self.read.get(&path) {
            Some((known, _)) if *known == fingerprint => return false,
            Some(_) => true,
            None => false,
        };
        if self.read.len() >= self.room.max(Self::LIMIT) {
            let listed = listed();
            self.read.retain(|p, _| listed.contains(p));
            // What is listed stays; leave room past it, rather than trimming on every read.
            self.room = self.read.len() * 2;
        }
        self.read.insert(path, (fingerprint, dims));
        changed
    }

    /// Remove a path that no longer exists. Returns `true` if it was previously cached.
    pub fn remove(&mut self, path: &Path) -> bool {
        self.read.remove(path).is_some()
    }

    /// The size of the image at `path`, whose file now has `fingerprint`, read with `read` only if
    /// it is not known for that fingerprint. Also says whether a size known before was for an older
    /// file. When the cache is full it keeps only the paths `listed` gives, so the images on screen
    /// are never read again for want of room.
    #[cfg(test)]
    pub fn get(
        &mut self,
        path: &Path,
        fingerprint: ImageFingerprint,
        listed: impl FnOnce() -> HashSet<PathBuf>,
        read: impl FnOnce() -> Option<(u32, u32)>,
    ) -> (Option<(u32, u32)>, bool) {
        if let Some((known, dims)) = self.read.get(path)
            && *known == fingerprint
        {
            return (*dims, false);
        }
        let dims = read();
        let changed = self.record(path.to_path_buf(), fingerprint, dims, listed);
        (dims, changed)
    }
}

/// The decoded images to let go of: those shown before and not now, and those shown before whose
/// file has changed. An image never shown was never decoded, so it has nothing to let go of.
pub fn images_to_release(
    shown_before: &HashSet<PathBuf>,
    shown_now: &HashSet<PathBuf>,
    changed: &HashSet<PathBuf>,
) -> HashSet<PathBuf> {
    shown_before
        .iter()
        .filter(|path| !shown_now.contains(*path) || changed.contains(*path))
        .cloned()
        .collect()
}

/// Which entries get a Grid thumbnail: still images, in order, while their decoded pixels fit the
/// budget. `size_of` gives an image's size, or `None` when it should not be decoded.
pub fn thumbnail_choices(
    entries: &[Entry],
    budget: u64,
    mut size_of: impl FnMut(&Entry) -> Option<(u32, u32)>,
) -> Vec<bool> {
    let mut left = budget;
    entries
        .iter()
        .map(|entry| {
            if !entry.is_previewable_image() || left == 0 {
                return false;
            }
            match size_of(entry).filter(|&size| fits_preview(size)) {
                Some((w, h)) if u64::from(w) * u64::from(h) <= left => {
                    left -= u64::from(w) * u64::from(h);
                    true
                }
                _ => false,
            }
        })
        .collect()
}

pub fn read_text_preview(path: &Path, max_bytes: usize, max_lines: usize) -> Option<String> {
    // Opening without blocking, then checking the kind, keeps a pipe named like a text file
    // from freezing the window.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    // Reject binary files containing NUL bytes.
    if buf.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().take(max_lines).collect();
    if text.lines().count() > max_lines {
        lines.push("…");
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::{
        browse::build_entry,
        entry::classify,
        test_support::{mkfifo, temp_dir},
    };
    use std::{io::Write, os::unix::fs::PermissionsExt};

    fn image_entry(name: &str) -> Entry {
        let path = PathBuf::from(format!("/pics/{name}"));
        let (category, kind_label) = classify(&path, false);
        Entry {
            name: name.into(),
            path,
            is_dir: false,
            is_symlink: false,
            symlink_target: None,
            size: 0,
            child_count: None,
            modified: None,
            mode: 0o644,
            identity: None,
            hidden: false,
            category,
            kind_label,
            trash_original: None,
        }
    }

    #[test]
    fn grid_thumbnails_stay_within_their_budget() {
        let entries: Vec<Entry> = [
            "a.jpg",
            "b.png",
            "c.png",
            "d.jpg",
            "e.png",
            "f.png",
            "notes.txt",
            "tall.png",
        ]
        .into_iter()
        .map(image_entry)
        .collect();
        let size_of = |e: &Entry| match e.name.as_str() {
            "a.jpg" | "c.png" | "d.jpg" => Some((6_000, 5_000)), // 30 MP each
            "e.png" => Some((2_000, 2_000)),
            "tall.png" => Some((100, 20_000)), // too tall for a texture
            _ => None,                         // b.png and f.png: not decodable here
        };
        assert_eq!(
            thumbnail_choices(&entries, THUMBNAIL_BUDGET_PIXELS, size_of),
            vec![true, false, true, false, true, false, false, false]
        );
        assert!(fits_preview((5_000, 8_000)));
        assert!(!fits_preview((7_000, 7_000)));
        assert!(!fits_preview((1_920, 20_000)));
    }

    #[test]
    fn an_image_size_comes_from_the_start_of_its_file_alone() {
        let root = temp_dir("pixels");
        image::RgbaImage::new(3, 2).save(root.join("tiny.png")).unwrap();
        assert_eq!(still_image_size(&root.join("tiny.png")), Some((3, 2)));

        // A large photo's size is read without reading the photo.
        image::RgbImage::new(5, 4).save(root.join("photo.jpg")).unwrap();
        let mut photo = fs::OpenOptions::new()
            .append(true)
            .open(root.join("photo.jpg"))
            .unwrap();
        photo.write_all(&vec![0u8; 4 << 20]).unwrap();
        assert_eq!(still_image_size(&root.join("photo.jpg")), Some((5, 4)));

        // A GIF decodes every frame, so Files never decodes one.
        image::RgbaImage::new(3, 2).save(root.join("loop.gif")).unwrap();
        assert_eq!(still_image_size(&root.join("loop.gif")), None);

        // A pipe in a picture's place is passed over without blocking.
        mkfifo(&root.join("pipe.png"));
        assert_eq!(still_image_size(&root.join("pipe.png")), None);

        let _ = fs::remove_dir_all(&root);
    }

    /// A WebP that starts with a VP8X chunk: canvas size and flags, then `rest` bytes of payload.
    fn extended_webp(width: u32, height: u32, flags: u8, rest: usize) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        out.extend_from_slice(&[flags, 0, 0, 0]);
        out.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        out.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        out.extend(std::iter::repeat_n(0u8, rest));
        out
    }

    #[test]
    fn a_webp_size_comes_from_its_first_chunk_and_animations_are_refused() {
        let root = temp_dir("webp");
        // Still, with EXIF (0x08) after more image data than Files reads.
        fs::write(root.join("photo.webp"), extended_webp(4000, 3000, 0x08, 400 << 10)).unwrap();
        assert_eq!(still_image_size(&root.join("photo.webp")), Some((4000, 3000)));
        // Animated (0x02).
        fs::write(root.join("loop.webp"), extended_webp(640, 480, 0x02, 1024)).unwrap();
        assert_eq!(still_image_size(&root.join("loop.webp")), None);
        assert_eq!(riff_webp_first_chunk(b"RIFF\0\0\0\0WEBPVP8L"), Some(WebPStart::Simple));
        assert_eq!(riff_webp_first_chunk(b"\x89PNG\r\n\x1a\n\0\0\0\0\0\0\0\0"), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pipe_is_never_read_for_a_preview() {
        let root = temp_dir("fifo-preview");
        let pipe = root.join("notes.txt");
        mkfifo(&pipe);
        // Opening a pipe with no writer would block forever without O_NONBLOCK.
        assert!(read_text_preview(&pipe, 1024, 10).is_none());
        let entry = build_entry(pipe, false).unwrap();
        assert!(!entry.is_previewable_text());
        assert!(!entry.is_previewable_image());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_full_size_cache_never_rereads_what_is_still_listed() {
        let paths: Vec<PathBuf> = (0..5_000).map(|i| PathBuf::from(format!("/pics/{i}.jpg"))).collect();
        let listed = || paths.iter().cloned().collect::<HashSet<_>>();
        let mut cache = ImageSizes::default();
        let mut reads = 0;
        for _pass in 0..2 {
            for path in &paths {
                cache.get(path, (0, 0, 1, None, 0, 0), listed, || {
                    reads += 1;
                    Some((1, 1))
                });
            }
        }
        assert_eq!(reads, 5_000);

        // A file that changed is read again, and said to have changed.
        let (_, changed) = cache.get(&paths[0], (0, 0, 2, None, 0, 0), listed, || Some((2, 2)));
        assert!(changed);
    }

    #[test]
    fn only_images_that_were_shown_are_released() {
        let set = |names: &[&str]| names.iter().map(PathBuf::from).collect::<HashSet<_>>();
        let released = images_to_release(&set(&["a", "b", "c"]), &set(&["b", "c", "d"]), &set(&["c", "gif"]));
        // a left the screen; c changed while shown; gif changed but was never decoded.
        assert_eq!(released, set(&["a", "c"]));
    }

    #[test]
    fn a_fingerprint_sees_a_same_size_same_time_replacement_and_a_permission_change() {
        let root = temp_dir("fingerprint");
        let pic = root.join("pic.bmp");
        fs::write(&pic, "one").unwrap();
        let then = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&pic)
            .unwrap()
            .set_modified(then)
            .unwrap();
        let first = image_fingerprint(&fs::metadata(&pic).unwrap());

        fs::write(root.join("new.bmp"), "two").unwrap();
        fs::File::options()
            .write(true)
            .open(root.join("new.bmp"))
            .unwrap()
            .set_modified(then)
            .unwrap();
        fs::rename(root.join("new.bmp"), &pic).unwrap();
        let replaced = image_fingerprint(&fs::metadata(&pic).unwrap());
        assert_ne!(first, replaced);

        // Older kernels move ctime only at the clock's coarse tick; give it one.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::set_permissions(&pic, fs::Permissions::from_mode(0o600)).unwrap();
        assert_ne!(replaced, image_fingerprint(&fs::metadata(&pic).unwrap()));

        let _ = fs::remove_dir_all(&root);
    }
}
