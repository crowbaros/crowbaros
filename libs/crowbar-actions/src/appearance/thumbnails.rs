// SPDX-License-Identifier: MIT
//! Small pictures of wallpaper files, kept between runs and made on worker threads.

mod cache;
mod queue;
#[cfg(test)]
mod tests;

pub use queue::{ThumbnailArrivals, ThumbnailQueue};

use crate::ActionError;
use cache::{Cache, Stamp};
use crowbar_theme::images;
use std::{
    io::Read,
    panic::catch_unwind,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, PoisonError},
};

const DECODED_LIMIT: u64 = 256 * 1024 * 1024;
const SOURCE_LIMIT: u64 = 128 * 1024 * 1024;
static DECODED: Budget = Budget::new(DECODED_LIMIT);
static SOURCES: Budget = Budget::new(SOURCE_LIMIT);

/// How large a card is on its display, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThumbnailSize {
    /// Covers a card of 384 × 216, for a display at 100%.
    Standard,
    /// Covers a card of 768 × 432, for a denser display or a large card.
    Dense,
}

impl ThumbnailSize {
    pub const fn pixels(self) -> (u32, u32) {
        match self {
            Self::Standard => (384, 216),
            Self::Dense => (768, 432),
        }
    }

    /// The smallest size that is sharp on a card this many physical pixels wide.
    pub const fn for_width(width: u32) -> Self {
        if width <= Self::Standard.pixels().0 {
            Self::Standard
        } else {
            Self::Dense
        }
    }
}

/// A wallpaper file and the size to show it at. The file is an image or the
/// saved desktop's pixels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbnailRequest {
    pub file: PathBuf,
    pub size: ThumbnailSize,
}

/// Straight RGBA pixels, at least as large as the card unless the source is smaller or very long.
#[derive(Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Thumbnail({} x {})", self.width, self.height)
    }
}

/// Small pictures from one cache folder. Get it from [`super::AppearancePaths::thumbnails`].
#[derive(Clone, Debug)]
pub struct Thumbnails {
    cache: Option<Arc<Cache>>,
}

impl Thumbnails {
    pub(super) fn new(folder: Option<PathBuf>) -> Self {
        Self::within(folder, cache::LIMIT)
    }

    /// Small pictures that take at most `limit` bytes in their folder.
    pub(super) fn within(folder: Option<PathBuf>, limit: u64) -> Self {
        Self {
            cache: folder.map(|folder| Arc::new(Cache::new(folder, limit))),
        }
    }

    /// Read the kept picture, or make and keep it. This blocks, so call it on a worker.
    pub fn get(&self, request: &ThumbnailRequest) -> Result<Thumbnail, ActionError> {
        let ThumbnailRequest { file: path, size } = request;
        let unreadable = |error: crowbar_fs::ReadError| ActionError::io(format!("Cannot read this picture: {error}"));
        let (mut file, meta) = crowbar_fs::open_regular_nonblock(path, Some(images::MAX_FILE)).map_err(unreadable)?;
        let stamp = Stamp::of(&meta);
        let key = stamp.key(path, *size);
        if let Some(kept) = self.cache.as_ref().and_then(|cache| cache.load(&key, *size)) {
            return Ok(kept);
        }
        let settled = stamp.settled();
        let _admitted = SOURCES.admit(meta.len());
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&mut file)
            .take(images::MAX_FILE)
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable(error.into()))?;
        let unchanged = settled && file.metadata().is_ok_and(|now| Stamp::of(&now) == stamp);
        crowbar_theme::store::verify_picture(path, &bytes).map_err(|error| unreadable(error.into()))?;
        let made = made_from(&bytes, *size)?;
        if let Some(cache) = self.cache.as_ref().filter(|_| unchanged) {
            let _ = cache.store(&key, &made);
        }
        Ok(made)
    }

    /// Read the picture kept under this name, or make one of the bytes `read` gives and keep it.
    pub(super) fn keep(
        &self,
        name: &str,
        size: ThumbnailSize,
        read: impl FnOnce() -> Result<Vec<u8>, ActionError>,
    ) -> Result<Thumbnail, ActionError> {
        let key = cache::named(name, size);
        if let Some(kept) = self.cache.as_ref().and_then(|cache| cache.load(&key, size)) {
            return Ok(kept);
        }
        let bytes = read()?;
        let made = made_from(&bytes, size)?;
        if let Some(cache) = &self.cache {
            let _ = cache.store(&key, &made);
        }
        Ok(made)
    }

    /// Start a queue for one view. `finish` turns a picture into what the view draws, on the worker.
    pub fn queue<T: Send + 'static>(
        &self,
        finish: impl Fn(Result<Thumbnail, ActionError>) -> T + Send + Sync + 'static,
    ) -> (ThumbnailQueue<T>, ThumbnailArrivals<T>) {
        let thumbnails = self.clone();
        ThumbnailQueue::start(queue::workers(), move |request, _| finish(thumbnails.get(request)))
    }
}

/// Shrink the bytes of a picture that has no file yet. Any number of threads may do this at once,
/// and they share the memory that thumbnails may use.
pub(super) fn shrink(bytes: &[u8]) -> Result<Thumbnail, ActionError> {
    made_from(bytes, ThumbnailSize::Standard)
}

fn made_from(bytes: &[u8], size: ThumbnailSize) -> Result<Thumbnail, ActionError> {
    catch_unwind(|| make(bytes, size)).unwrap_or_else(|_| Err(ActionError::invalid_input("This picture is damaged.")))
}

fn make(bytes: &[u8], size: ThumbnailSize) -> Result<Thumbnail, ActionError> {
    let (width, height) = size.pixels();
    let picture =
        images::cover(bytes, width, height, |size| DECODED.admit(size)).map_err(ActionError::invalid_input)?;
    Ok(Thumbnail {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
    })
}

struct Budget {
    limit: u64,
    used: Mutex<u64>,
    freed: Condvar,
}

impl Budget {
    const fn new(limit: u64) -> Self {
        Self {
            limit,
            used: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    fn admit(&self, bytes: u64) -> Admitted<'_> {
        let bytes = bytes.min(self.limit);
        let used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let mut used = self
            .freed
            .wait_while(used, |used| *used + bytes > self.limit)
            .unwrap_or_else(PoisonError::into_inner);
        *used += bytes;
        Admitted { budget: self, bytes }
    }
}

struct Admitted<'a> {
    budget: &'a Budget,
    bytes: u64,
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        *self.budget.used.lock().unwrap_or_else(PoisonError::into_inner) -= self.bytes;
        self.budget.freed.notify_all();
    }
}
