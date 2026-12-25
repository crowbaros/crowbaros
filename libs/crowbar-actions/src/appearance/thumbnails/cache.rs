// SPDX-License-Identifier: MIT

use super::{Thumbnail, ThumbnailSize};
use image::{
    ExtendedColorType, ImageDecoder, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngDecoder, PngEncoder},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, Metadata, Permissions},
    io::{self, Cursor, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) const LIMIT: u64 = 128 * 1024 * 1024;
const FORMAT: &[u8] = b"crowbar-thumbnail-v1";
const SUFFIX: &str = ".thumbnail";
const TEMP_PREFIX: &str = "thumbnail";
const TEMP_START: &str = ".thumbnail.";
const CHECKSUM: usize = 32;
const MAX_ENTRY: u64 = 8 * 1024 * 1024;
const CLOCK_STEP: Duration = Duration::from_millis(20);
const USE_STEP: Duration = Duration::from_secs(60 * 60);
const ABANDONED: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    inode: u64,
    len: u64,
    changed: (i64, i64),
}

impl Stamp {
    pub(super) fn of(meta: &Metadata) -> Self {
        Self {
            inode: meta.ino(),
            len: meta.len(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    pub(super) fn settled(&self) -> bool {
        let (seconds, nanos) = self.changed;
        let changed = Duration::new(seconds.max(0) as u64, nanos.clamp(0, 999_999_999) as u32);
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|now| now.saturating_sub(changed) > CLOCK_STEP)
    }

    pub(super) fn key(&self, path: &Path, size: ThumbnailSize) -> String {
        let (width, height) = size.pixels();
        let digest = Sha256::new()
            .chain_update(FORMAT)
            .chain_update(width.to_le_bytes())
            .chain_update(height.to_le_bytes())
            .chain_update(self.inode.to_le_bytes())
            .chain_update(self.len.to_le_bytes())
            .chain_update(self.changed.0.to_le_bytes())
            .chain_update(self.changed.1.to_le_bytes())
            .chain_update(path.as_os_str().as_bytes())
            .finalize();
        text(&digest)
    }
}

fn text(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn named(name: &str, size: ThumbnailSize) -> String {
    let (width, height) = size.pixels();
    let digest = Sha256::new()
        .chain_update(FORMAT)
        .chain_update(b"named")
        .chain_update(width.to_le_bytes())
        .chain_update(height.to_le_bytes())
        .chain_update(name)
        .finalize();
    text(&digest)
}

#[derive(Debug)]
pub(super) struct Cache {
    folder: PathBuf,
    limit: u64,
}

fn checksum(key: &str, png: &[u8]) -> [u8; CHECKSUM] {
    Sha256::new().chain_update(key).chain_update(png).finalize().into()
}

fn elapsed(time: io::Result<SystemTime>) -> Duration {
    time.ok().and_then(|time| time.elapsed().ok()).unwrap_or_default()
}

impl Cache {
    pub(super) fn new(folder: PathBuf, limit: u64) -> Self {
        Self { folder, limit }
    }

    pub(super) fn entry(&self, key: &str) -> PathBuf {
        self.folder.join(format!("{key}{SUFFIX}"))
    }

    pub(super) fn load(&self, key: &str, size: ThumbnailSize) -> Option<Thumbnail> {
        let (mut file, meta) = crowbar_fs::open_regular_nonblock(&self.entry(key), Some(MAX_ENTRY)).ok()?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&mut file).take(MAX_ENTRY).read_to_end(&mut bytes).ok()?;
        let (sum, png) = bytes.split_first_chunk::<CHECKSUM>()?;
        let picture = (*sum == checksum(key, png)).then(|| decode(png, size)).flatten()?;
        if elapsed(meta.modified()) > USE_STEP {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(picture)
    }

    pub(super) fn store(&self, key: &str, picture: &Thumbnail) -> io::Result<()> {
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
            .write_image(&picture.rgba, picture.width, picture.height, ExtendedColorType::Rgba8)
            .map_err(io::Error::other)?;
        crowbar_fs::ensure_dir(&self.folder, 0o700)?;
        if fs::metadata(&self.folder)?.mode() & 0o077 != 0 {
            fs::set_permissions(&self.folder, Permissions::from_mode(0o700))?;
        }
        let (temp, mut file) = crowbar_fs::create_private_temp(&self.folder, TEMP_PREFIX, 0o600)?;
        let written = file
            .write_all(&checksum(key, &png))
            .and_then(|()| file.write_all(&png))
            .and_then(|()| fs::rename(&temp, self.entry(key)));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        self.prune()?;
        written
    }

    fn prune(&self) -> io::Result<()> {
        let mut kept = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            if name.ends_with(SUFFIX) {
                kept.push((meta.modified()?, meta.len(), entry.path()));
            } else if name.starts_with(TEMP_START) && elapsed(meta.modified()) > ABANDONED {
                let _ = fs::remove_file(entry.path());
            }
        }
        let mut total: u64 = kept.iter().map(|(_, len, _)| len).sum();
        if total > self.limit {
            kept.sort_unstable();
            for (_, len, path) in kept {
                if total <= self.limit {
                    break;
                }
                match fs::remove_file(path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => total -= len,
                }
            }
        }
        Ok(())
    }
}

fn decode(png: &[u8], size: ThumbnailSize) -> Option<Thumbnail> {
    let edge = size.pixels().0 * 2;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(edge);
    limits.max_image_height = Some(edge);
    let decoder = PngDecoder::with_limits(Cursor::new(png), limits).ok()?;
    let (width, height) = decoder.dimensions();
    if decoder.color_type() != image::ColorType::Rgba8 || width.max(height) > edge {
        return None;
    }
    let mut rgba = vec![0; usize::try_from(decoder.total_bytes()).ok()?];
    decoder.read_image(&mut rgba).ok()?;
    Some(Thumbnail { width, height, rgba })
}
