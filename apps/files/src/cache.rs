// SPDX-License-Identifier: MIT
//! Generation-tagged, concurrency-bounded async caches for Miller-column directory listings,
//! image-header dimension probing, and inspector text previews.
//!
//! Follows the single-slot generation-tagged pattern proven in `apps/viewer/src/view_model.rs`:
//! at most one worker runs per cache at a time, and late completions from superseded generations
//! are discarded without clobbering newer state or releasing a newer worker's slot.

use crate::fs_model::{Entry, ImageFingerprint, ImageProbeOutcome, ImageSizes};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

fn dedup_paths(paths: Vec<PathBuf>) -> (Vec<PathBuf>, HashSet<PathBuf>) {
    let mut deduped = Vec::with_capacity(paths.len());
    let mut seen = HashSet::with_capacity(paths.len());
    for path in paths {
        if seen.insert(path.clone()) {
            deduped.push(path);
        }
    }
    (deduped, seen)
}

/// Bounded batch of Miller-column directories to read on a background worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnsRequest {
    generation: u64,
    serial: u64,
    pub dirs: Vec<PathBuf>,
}

/// Generation-tagged cache of directory listings used by Miller columns (ancestors and selected
/// child folder preview). `Render::render()` only reads this cache in memory.
#[derive(Default)]
pub struct ColumnsCache {
    generation: u64,
    serial: u64,
    pending: Option<ColumnsRequest>,
    wanted: Vec<PathBuf>,
    entries: HashMap<PathBuf, Vec<Entry>>,
    failed: HashSet<PathBuf>,
}

impl ColumnsCache {
    /// Drop all cached listings and advance the generation. Any in-flight worker retains its
    /// concurrency slot until it finishes, at which point its results are discarded.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
        self.failed.clear();
    }

    /// Declare the directories currently needed for Miller columns and evict anything else.
    pub fn set_wanted(&mut self, wanted: Vec<PathBuf>) {
        let (deduped, seen) = dedup_paths(wanted);
        self.entries.retain(|dir, _| seen.contains(dir));
        self.failed.retain(|dir| seen.contains(dir));
        self.wanted = deduped;
    }

    /// Take the next batch of uncached wanted directories if no worker is already running.
    pub fn request(&mut self) -> Option<ColumnsRequest> {
        if self.pending.is_some() {
            return None;
        }
        let dirs: Vec<PathBuf> = self
            .wanted
            .iter()
            .filter(|dir| !self.entries.contains_key(*dir) && !self.failed.contains(*dir))
            .cloned()
            .collect();
        if dirs.is_empty() {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let req = ColumnsRequest {
            generation: self.generation,
            serial: self.serial,
            dirs,
        };
        self.pending = Some(req.clone());
        Some(req)
    }

    /// Complete a worker request. Returns `true` only if the results belonged to the current
    /// generation and were applied; always releases this request's slot when it matches `pending`.
    pub fn finish(&mut self, request: &ColumnsRequest, results: Vec<(PathBuf, Result<Vec<Entry>, String>)>) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        if request.generation != self.generation {
            return false;
        }
        let wanted: HashSet<&Path> = self.wanted.iter().map(PathBuf::as_path).collect();
        for (dir, result) in results {
            if !wanted.contains(dir.as_path()) {
                continue;
            }
            match result {
                Ok(entries) => {
                    self.failed.remove(&dir);
                    self.entries.insert(dir, entries);
                }
                Err(_) => {
                    self.entries.remove(&dir);
                    self.failed.insert(dir);
                }
            }
        }
        true
    }

    /// Pure in-memory lookup of a cached Miller-column directory.
    pub fn get(&self, dir: &Path) -> Option<&[Entry]> {
        self.entries.get(dir).map(Vec::as_slice)
    }

    pub fn is_failed(&self, dir: &Path) -> bool {
        self.failed.contains(dir)
    }
}

/// Bounded batch of image paths to stat and header-probe on a background worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageProbeRequest {
    generation: u64,
    serial: u64,
    pub items: Vec<(PathBuf, Option<ImageFingerprint>)>,
}

/// Generation-tagged async cache wrapping [`ImageSizes`]. `Render::render()` only calls
/// [`Self::cached_dims`] and [`Self::take_stale_images`]; all `fs::metadata` and image header
/// reads happen on a background worker.
#[derive(Default)]
pub struct ImageProbeCache {
    generation: u64,
    serial: u64,
    pending: Option<ImageProbeRequest>,
    wanted: Vec<PathBuf>,
    verified: HashSet<PathBuf>,
    sizes: ImageSizes,
    stale_images: HashSet<PathBuf>,
}

impl ImageProbeCache {
    /// Mark all cached image fingerprints for background re-verification without clearing known
    /// dimensions immediately (so unchanged images do not flicker during a reload).
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.verified.clear();
    }

    /// Set the ordered list of previewable image paths currently needed by Grid, Inspector, or
    /// Quick Preview. Paths that leave the wanted set are pruned from `verified` so revisiting a
    /// folder re-stats its images (and recovers paths evicted when `ImageSizes` trims at `LIMIT`).
    pub fn set_wanted(&mut self, wanted: Vec<PathBuf>) {
        let (deduped, seen) = dedup_paths(wanted);
        self.verified.retain(|path| seen.contains(path));
        self.wanted = deduped;
    }

    /// Request up to `batch_size` unverified wanted images if no probe worker is already running.
    pub fn request(&mut self, batch_size: usize) -> Option<ImageProbeRequest> {
        if self.pending.is_some() || batch_size == 0 {
            return None;
        }
        let items: Vec<(PathBuf, Option<ImageFingerprint>)> = self
            .wanted
            .iter()
            .filter(|path| !self.verified.contains(*path))
            .take(batch_size)
            .map(|path| (path.clone(), self.sizes.fingerprint(path)))
            .collect();
        if items.is_empty() {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let req = ImageProbeRequest {
            generation: self.generation,
            serial: self.serial,
            items,
        };
        self.pending = Some(req.clone());
        Some(req)
    }

    /// Apply a completed background probe batch. Returns `true` if applied to the current
    /// generation; rejects stale/duplicate batches without releasing a newer worker.
    pub fn finish(
        &mut self,
        request: &ImageProbeRequest,
        outcomes: Vec<ImageProbeOutcome>,
        listed: impl FnOnce() -> HashSet<PathBuf>,
    ) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        if request.generation != self.generation {
            return false;
        }
        let mut listed_fn = Some(listed);
        let mut listed_cache: Option<HashSet<PathBuf>> = None;
        let wanted: HashSet<&Path> = self.wanted.iter().map(PathBuf::as_path).collect();
        for outcome in outcomes {
            match outcome {
                ImageProbeOutcome::Unchanged(path) => {
                    if wanted.contains(path.as_path()) {
                        self.verified.insert(path);
                    }
                }
                ImageProbeOutcome::Probed {
                    path,
                    fingerprint,
                    dims,
                } => {
                    let changed = self.sizes.record(path.clone(), fingerprint, dims, || {
                        if let Some(f) = listed_fn.take() {
                            listed_cache = Some(f());
                        }
                        listed_cache.clone().unwrap_or_default()
                    });
                    if changed {
                        self.stale_images.insert(path.clone());
                    }
                    if wanted.contains(path.as_path()) {
                        self.verified.insert(path);
                    }
                }
                ImageProbeOutcome::Missing(path) => {
                    if self.sizes.remove(&path) {
                        self.stale_images.insert(path.clone());
                    }
                    if wanted.contains(path.as_path()) {
                        self.verified.insert(path);
                    }
                }
            }
        }
        true
    }

    /// Pure in-memory lookup of probed still-image dimensions. Returns `None` if not yet probed or
    /// if the file is not a decodable still image.
    pub fn cached_dims(&self, path: &Path) -> Option<(u32, u32)> {
        self.sizes.cached(path).flatten()
    }

    /// Drain images whose on-disk fingerprint changed since GPUI last decoded them.
    pub fn take_stale_images(&mut self) -> HashSet<PathBuf> {
        std::mem::take(&mut self.stale_images)
    }
}

/// Request to read an inspector text preview on a background worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPreviewRequest {
    generation: u64,
    serial: u64,
    pub path: PathBuf,
}

/// Generation-tagged, single-slot cache for the inspector's selected text/code file snippet.
#[derive(Default)]
pub struct TextPreviewCache {
    generation: u64,
    serial: u64,
    pending: Option<TextPreviewRequest>,
    wanted: Option<PathBuf>,
    loaded_for: Option<PathBuf>,
    text: Option<String>,
}

impl TextPreviewCache {
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loaded_for = None;
        self.text = None;
    }

    /// Update the desired preview path without spawning work yet.
    pub fn set_wanted(&mut self, target: Option<&Path>) {
        if self.wanted.as_deref() == target {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.wanted = target.map(Path::to_path_buf);
        self.loaded_for = None;
        self.text = None;
    }

    /// Take the next preview request if no worker is already running and the wanted file is not
    /// loaded yet.
    pub fn request(&mut self) -> Option<TextPreviewRequest> {
        if self.pending.is_some() {
            return None;
        }
        let path = self.wanted.as_ref()?;
        if self.loaded_for.as_deref() == Some(path.as_path()) {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let req = TextPreviewRequest {
            generation: self.generation,
            serial: self.serial,
            path: path.clone(),
        };
        self.pending = Some(req.clone());
        Some(req)
    }

    pub fn finish(&mut self, request: &TextPreviewRequest, text: Option<String>) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        if request.generation != self.generation || self.wanted.as_deref() != Some(request.path.as_path()) {
            return false;
        }
        self.text = text;
        self.loaded_for = Some(request.path.clone());
        true
    }

    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::classify;

    fn dummy_entry(path: &str) -> Entry {
        let p = PathBuf::from(path);
        let (category, kind_label) = classify(&p, false);
        Entry {
            name: p.file_name().unwrap().to_string_lossy().into_owned(),
            path: p,
            is_dir: false,
            is_symlink: false,
            symlink_target: None,
            size: 10,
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
    fn columns_cache_bounds_concurrency_and_rejects_stale_generations() {
        let mut cache = ColumnsCache::default();
        let a = PathBuf::from("/a");
        let b = PathBuf::from("/b");
        cache.set_wanted(vec![a.clone(), b.clone(), a.clone()]);

        let first = cache.request().unwrap();
        assert_eq!(first.dirs, vec![a.clone(), b.clone()]);
        assert!(cache.request().is_none(), "only one columns worker may run at once");

        // Invalidate while the first worker is still running.
        cache.invalidate();
        cache.set_wanted(vec![b.clone()]);
        assert!(
            cache.request().is_none(),
            "old worker still holds concurrency slot until it finishes"
        );

        // Stale completion is rejected, releasing the slot for the new generation.
        assert!(!cache.finish(&first, vec![(b.clone(), Ok(vec![dummy_entry("/b/old.txt")]))]));
        assert!(cache.get(&b).is_none());

        let second = cache.request().unwrap();
        assert_eq!(second.dirs, vec![b.clone()]);
        // Duplicate completion of the old request cannot release the new worker.
        assert!(!cache.finish(&first, vec![]));
        assert!(cache.request().is_none());

        assert!(cache.finish(&second, vec![(b.clone(), Ok(vec![dummy_entry("/b/new.txt")]))]));
        assert_eq!(cache.get(&b).unwrap()[0].name, "new.txt");
        assert!(cache.request().is_none(), "cached dir is not re-requested");
    }

    #[test]
    fn columns_cache_records_failures_without_retrying_until_invalidated() {
        let mut cache = ColumnsCache::default();
        let locked = PathBuf::from("/locked");
        cache.set_wanted(vec![locked.clone()]);
        let req = cache.request().unwrap();
        assert!(cache.finish(&req, vec![(locked.clone(), Err("denied".into()))]));
        assert!(cache.is_failed(&locked));
        assert!(cache.request().is_none());

        cache.invalidate();
        assert!(!cache.is_failed(&locked));
        assert_eq!(cache.request().unwrap().dirs, vec![locked]);
    }

    #[test]
    fn image_probe_cache_batches_detects_changes_and_rejects_stale_batches() {
        let mut cache = ImageProbeCache::default();
        let p1 = PathBuf::from("/pics/1.png");
        let p2 = PathBuf::from("/pics/2.png");
        let p3 = PathBuf::from("/pics/3.png");
        cache.set_wanted(vec![p1.clone(), p2.clone(), p3.clone()]);

        let batch1 = cache.request(2).unwrap();
        assert_eq!(batch1.items, vec![(p1.clone(), None), (p2.clone(), None)]);
        assert!(cache.request(2).is_none(), "single probe worker at a time");

        let fp1 = (1, 10, 100, None, 1, 0);
        let fp2 = (1, 20, 200, None, 1, 0);
        assert!(cache.finish(
            &batch1,
            vec![
                ImageProbeOutcome::Probed {
                    path: p1.clone(),
                    fingerprint: fp1,
                    dims: Some((800, 600)),
                },
                ImageProbeOutcome::Probed {
                    path: p2.clone(),
                    fingerprint: fp2,
                    dims: None,
                },
            ],
            HashSet::new,
        ));
        assert_eq!(cache.cached_dims(&p1), Some((800, 600)));
        assert_eq!(cache.cached_dims(&p2), None);
        assert!(cache.take_stale_images().is_empty());

        // Remaining image is batched next.
        let batch2 = cache.request(2).unwrap();
        assert_eq!(batch2.items, vec![(p3.clone(), None)]);
        cache.invalidate();
        // Old worker result is rejected on generation mismatch.
        assert!(!cache.finish(
            &batch2,
            vec![ImageProbeOutcome::Probed {
                path: p3.clone(),
                fingerprint: (1, 30, 300, None, 1, 0),
                dims: Some((64, 64)),
            }],
            HashSet::new,
        ));
        assert_eq!(cache.cached_dims(&p3), None);

        // After invalidation, known fingerprints are passed so unchanged files skip header reads,
        // and changed files flag stale_images so GPUI evicts the old decoded image.
        let reverify = cache.request(2).unwrap();
        assert_eq!(reverify.items, vec![(p1.clone(), Some(fp1)), (p2.clone(), Some(fp2))]);
        let fp1_new = (1, 10, 150, None, 2, 0);
        assert!(cache.finish(
            &reverify,
            vec![
                ImageProbeOutcome::Probed {
                    path: p1.clone(),
                    fingerprint: fp1_new,
                    dims: Some((1024, 768)),
                },
                ImageProbeOutcome::Unchanged(p2.clone()),
            ],
            HashSet::new,
        ));
        assert_eq!(cache.cached_dims(&p1), Some((1024, 768)));
        assert_eq!(cache.take_stale_images(), HashSet::from([p1]));
    }

    #[test]
    fn image_probe_cache_reprobes_paths_after_leaving_and_revisiting_folder() {
        let mut cache = ImageProbeCache::default();
        let pic = PathBuf::from("/album/cover.png");
        let fp1 = (1, 1, 100, None, 1, 0);
        cache.set_wanted(vec![pic.clone()]);
        let req = cache.request(8).unwrap();
        assert!(cache.finish(
            &req,
            vec![ImageProbeOutcome::Probed {
                path: pic.clone(),
                fingerprint: fp1,
                dims: Some((640, 480)),
            }],
            || HashSet::from([pic.clone()]),
        ));
        assert!(cache.request(8).is_none());

        // Navigate away so `pic` leaves `wanted`, and exceed `ImageSizes::LIMIT` elsewhere so
        // `pic` is evicted from `sizes`.
        let others: Vec<PathBuf> = (0..=ImageSizes::LIMIT)
            .map(|i| PathBuf::from(format!("/other/{i}.png")))
            .collect();
        cache.set_wanted(others.clone());
        let listed: HashSet<PathBuf> = others.iter().cloned().collect();
        while let Some(batch) = cache.request(256) {
            let outcomes = batch
                .items
                .iter()
                .enumerate()
                .map(|(idx, (p, _))| ImageProbeOutcome::Probed {
                    path: p.clone(),
                    fingerprint: (2, idx as u64, 10, None, 1, 0),
                    dims: Some((10, 10)),
                })
                .collect();
            assert!(cache.finish(&batch, outcomes, || listed.clone()));
        }
        assert_eq!(cache.cached_dims(&pic), None, "off-screen image was trimmed at LIMIT");

        // Returning to `/album` must re-probe `pic` rather than skipping it as stale-verified.
        cache.set_wanted(vec![pic.clone()]);
        let revisit = cache.request(8).expect("revisited path must be probed again");
        assert_eq!(revisit.items, vec![(pic.clone(), None)]);
        assert!(cache.finish(
            &revisit,
            vec![ImageProbeOutcome::Probed {
                path: pic.clone(),
                fingerprint: fp1,
                dims: Some((640, 480)),
            }],
            || HashSet::from([pic.clone()]),
        ));
        assert_eq!(cache.cached_dims(&pic), Some((640, 480)));
    }

    #[test]
    fn text_preview_cache_bounds_concurrency_and_discards_late_results() {
        let mut cache = TextPreviewCache::default();
        let a = PathBuf::from("/a.txt");
        let b = PathBuf::from("/b.txt");
        let c = PathBuf::from("/c.txt");

        cache.set_wanted(Some(&a));
        let req_a = cache.request().unwrap();
        assert!(cache.request().is_none(), "only one preview worker may run at once");

        // Rapid scrolling to b then c must not spawn additional workers while req_a is in flight.
        cache.set_wanted(Some(&b));
        assert!(cache.request().is_none());
        cache.set_wanted(Some(&c));
        assert!(cache.request().is_none());

        // Late completion for `a` is discarded and releases the single slot for `c`.
        assert!(!cache.finish(&req_a, Some("old a".into())));
        assert_eq!(cache.text(), None);

        let req_c = cache.request().unwrap();
        assert_eq!(req_c.path, c);
        assert!(!cache.finish(&req_a, Some("dup".into())));
        assert!(cache.finish(&req_c, Some("fresh c".into())));
        assert_eq!(cache.text(), Some("fresh c"));
        assert!(cache.request().is_none());

        cache.set_wanted(None);
        assert_eq!(cache.text(), None);
        assert!(cache.request().is_none());
    }
}
