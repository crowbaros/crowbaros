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
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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

    /// Release the concurrency slot if a worker panicked before returning results.
    /// For the current generation, marks the request's directories as failed so scheduling does
    /// not respawn the same panicking request in a tight loop.
    pub fn abort_pending(&mut self, request: &ColumnsRequest) {
        if self.pending.as_ref() != Some(request) {
            return;
        }
        self.pending = None;
        if request.generation == self.generation {
            for dir in &request.dirs {
                self.entries.remove(dir);
                self.failed.insert(dir.clone());
            }
        }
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
/// [`Self::dims_for_render`] and [`Self::take_stale_images`]; all `fs::metadata` and image header
/// reads happen on a background worker.
#[derive(Default)]
pub struct ImageProbeCache {
    generation: u64,
    serial: u64,
    pending: Option<ImageProbeRequest>,
    unverified_while_pending: HashSet<PathBuf>,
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
        self.unverified_while_pending.clear();
    }

    /// Set the ordered list of previewable image paths currently needed by Grid, Inspector, or
    /// Quick Preview. Paths that leave the wanted set are pruned from `verified` so revisiting a
    /// folder re-stats its images (and recovers paths evicted when `ImageSizes` trims at `LIMIT`).
    pub fn set_wanted(&mut self, wanted: Vec<PathBuf>) {
        let (deduped, seen) = dedup_paths(wanted);
        self.verified.retain(|path| seen.contains(path));
        if let Some(pending) = &self.pending {
            for (path, _) in &pending.items {
                if !seen.contains(path) {
                    self.unverified_while_pending.insert(path.clone());
                }
            }
        }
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
        let invalidated_during_batch = std::mem::take(&mut self.unverified_while_pending);
        if request.generation != self.generation {
            return false;
        }
        let mut listed_fn = Some(listed);
        let mut listed_cache: Option<HashSet<PathBuf>> = None;
        let wanted: HashSet<&Path> = self.wanted.iter().map(PathBuf::as_path).collect();
        for outcome in outcomes {
            match outcome {
                ImageProbeOutcome::Unchanged(path) => {
                    if invalidated_during_batch.contains(&path) {
                        continue;
                    }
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
                    if !invalidated_during_batch.contains(&path) && wanted.contains(path.as_path()) {
                        self.verified.insert(path);
                    }
                }
                ImageProbeOutcome::Missing(path) => {
                    if self.sizes.remove(&path) {
                        self.stale_images.insert(path.clone());
                    }
                    if !invalidated_during_batch.contains(&path) && wanted.contains(path.as_path()) {
                        self.verified.insert(path);
                    }
                }
            }
        }
        true
    }

    /// Release the concurrency slot if a worker panicked before returning outcomes.
    /// For the current generation, drops any previously cached dimensions (releasing any on-screen
    /// decode) and marks the batch's paths verified so scheduling moves on without spin-looping or
    /// reauthorizing stale sizes. Returns `true` when visible state changed and should repaint.
    pub fn abort_pending(&mut self, request: &ImageProbeRequest) -> bool {
        if self.pending.as_ref() != Some(request) {
            return false;
        }
        self.pending = None;
        let invalidated_during_batch = std::mem::take(&mut self.unverified_while_pending);
        if request.generation == self.generation {
            for (path, _) in &request.items {
                if self.sizes.remove(path) {
                    self.stale_images.insert(path.clone());
                }
                if !invalidated_during_batch.contains(path) && self.wanted.iter().any(|w| w == path) {
                    self.verified.insert(path.clone());
                }
            }
            return true;
        }
        false
    }

    /// Drop `path` from `verified` so it is re-probed before authorizing a fresh GPUI decode
    /// (for example when opening Quick Preview or Inspector on a Grid image that sat outside
    /// the thumbnail budget and was never decoded). If a probe batch containing `path` is already
    /// in flight, records it so that stale batch cannot re-mark `path` verified when it finishes.
    pub fn unverify(&mut self, path: &Path) {
        self.verified.remove(path);
        if self
            .pending
            .as_ref()
            .is_some_and(|req| req.items.iter().any(|(p, _)| p == path))
        {
            self.unverified_while_pending.insert(path.to_path_buf());
        }
    }

    /// Whether `path` has been stat-verified in the current wanted/generation epoch.
    pub fn is_verified(&self, path: &Path) -> bool {
        self.verified.contains(path)
    }

    /// Pure in-memory lookup of probed still-image dimensions authorized for rendering.
    ///
    /// Off-screen images (`already_on_screen == false`) MUST be verified before authorizing a fresh
    /// GPUI decode, so an externally replaced file (e.g. a still WebP swapped for an animated WebP
    /// while off-screen) can never begin decoding using stale cached dimensions. Images that are
    /// already decoded on screen (`already_on_screen == true`) may retain their known dimensions
    /// across an in-place reload until background re-probing flags them stale.
    pub fn dims_for_render(&self, path: &Path, already_on_screen: bool) -> Option<(u32, u32)> {
        if already_on_screen || self.verified.contains(path) {
            self.sizes.cached(path).flatten()
        } else {
            None
        }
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

    /// Release the concurrency slot if a worker panicked before returning a preview.
    /// For the current generation, marks the wanted path as loaded with `None` so scheduling
    /// does not retry the panicking file in a tight loop.
    pub fn abort_pending(&mut self, request: &TextPreviewRequest) {
        if self.pending.as_ref() != Some(request) {
            return;
        }
        self.pending = None;
        if request.generation == self.generation && self.wanted.as_deref() == Some(request.path.as_path()) {
            self.text = None;
            self.loaded_for = Some(request.path.clone());
        }
    }

    pub fn text_for(&self, path: &Path) -> Option<&str> {
        (self.loaded_for.as_deref() == Some(path))
            .then_some(self.text.as_deref())
            .flatten()
    }
}

/// Maximum number of already-cancelled workers allowed to unwind in the background across this
/// queue before new loads wait. Allowing a small number lets navigation recover immediately from a
/// hung network mount while still capping worker-pool usage under rapid repeated refreshes,
/// searches, or split/collapse cycles (after `MAX_CANCELLED_IN_FLIGHT` hung syscalls, further
/// loads wait in `queued` rather than leaking unbounded threads).
const MAX_CANCELLED_IN_FLIGHT: usize = 3;

struct PaneLoadSlot<J> {
    active: Option<(u64, Arc<AtomicBool>)>,
    queued: Option<(u64, Arc<AtomicBool>, J)>,
}

impl<J> Default for PaneLoadSlot<J> {
    fn default() -> Self {
        Self {
            active: None,
            queued: None,
        }
    }
}

/// Per-pane bounded scheduler for directory/search/recents/preview loads. Cancels superseded
/// in-flight scans immediately, lets fresh navigations start even if an earlier mount read is
/// hung (up to [`MAX_CANCELLED_IN_FLIGHT`] cancelled workers queue-wide, including from closed
/// split panes), and coalesces any excess rapid requests into a single latest waiting job per pane.
pub struct PaneLoadQueue<J> {
    slots: HashMap<u64, PaneLoadSlot<J>>,
    cancelled_in_flight: Vec<(u64, u64)>,
}

impl<J> Default for PaneLoadQueue<J> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            cancelled_in_flight: Vec::new(),
        }
    }
}

impl<J> PaneLoadQueue<J> {
    /// Submit a load job for `pane_id`. Cancels any running or previously queued load for that
    /// pane. Returns `Some(job)` when the job may start immediately, or `None` when the global
    /// cancelled-worker cap is full (in which case `job` replaces any waiting job).
    pub fn enqueue(&mut self, pane_id: u64, generation: u64, cancel: Arc<AtomicBool>, job: J) -> Option<J> {
        let slot = self.slots.entry(pane_id).or_default();
        if let Some((_, old_cancel, _)) = slot.queued.take() {
            old_cancel.store(true, Ordering::Relaxed);
        }
        if let Some((active_gen, active_cancel)) = slot.active.as_ref() {
            active_cancel.store(true, Ordering::Relaxed);
            if self.cancelled_in_flight.len() < MAX_CANCELLED_IN_FLIGHT {
                self.cancelled_in_flight.push((pane_id, *active_gen));
                slot.active = Some((generation, cancel));
                return Some(job);
            }
            slot.queued = Some((generation, cancel, job));
            return None;
        }
        if self.cancelled_in_flight.len() >= MAX_CANCELLED_IN_FLIGHT {
            slot.queued = Some((generation, cancel, job));
            return None;
        }
        slot.active = Some((generation, cancel));
        Some(job)
    }

    /// Mark a finished worker (normally or after a panic). Releases its slot and promotes every
    /// waiting latest job that can now run within [`MAX_CANCELLED_IN_FLIGHT`].
    pub fn finish(&mut self, pane_id: u64, generation: u64) -> Vec<J> {
        let mut active_freed = false;
        let mut matched = false;
        if let Some(slot) = self.slots.get_mut(&pane_id)
            && slot.active.as_ref().is_some_and(|(g, _)| *g == generation)
        {
            slot.active = None;
            active_freed = true;
            matched = true;
        } else if let Some(pos) = self
            .cancelled_in_flight
            .iter()
            .position(|&(p, g)| p == pane_id && g == generation)
        {
            self.cancelled_in_flight.swap_remove(pos);
            matched = true;
        }
        if !matched {
            return Vec::new();
        }

        // Visit candidate panes deterministically: finishing pane first, then remaining panes in
        // ascending ID order, promoting idle (`active.is_none()`) queued panes before panes that
        // need to retire another active worker.
        let mut rest: Vec<u64> = self.slots.keys().copied().filter(|&id| id != pane_id).collect();
        rest.sort_unstable();
        let mut candidates = Vec::with_capacity(self.slots.len());
        if self.slots.contains_key(&pane_id) {
            candidates.push(pane_id);
        }
        candidates.extend(rest);

        let mut promoted = Vec::new();
        // Pass 1: idle slots (`active.is_none()`) add zero cancelled workers.
        for &target_pane in &candidates {
            let Some(slot) = self.slots.get_mut(&target_pane) else {
                continue;
            };
            if slot.queued.is_none() || slot.active.is_some() {
                continue;
            }
            let under_cap = self.cancelled_in_flight.len() < MAX_CANCELLED_IN_FLIGHT;
            if !under_cap && !active_freed {
                continue;
            }
            if !under_cap {
                active_freed = false;
            }
            if let Some((next_gen, next_cancel, next_job)) = slot.queued.take() {
                slot.active = Some((next_gen, next_cancel));
                promoted.push(next_job);
            }
        }
        // Pass 2: slots replacing an already-running worker consume one cancelled-worker slot.
        for &target_pane in &candidates {
            if self.cancelled_in_flight.len() >= MAX_CANCELLED_IN_FLIGHT {
                break;
            }
            let Some(slot) = self.slots.get_mut(&target_pane) else {
                continue;
            };
            if slot.queued.is_none() || slot.active.is_none() {
                continue;
            }
            if let Some((active_gen, active_cancel)) = slot.active.take() {
                active_cancel.store(true, Ordering::Relaxed);
                self.cancelled_in_flight.push((target_pane, active_gen));
            }
            if let Some((next_gen, next_cancel, next_job)) = slot.queued.take() {
                slot.active = Some((next_gen, next_cancel));
                promoted.push(next_job);
            }
        }

        if self
            .slots
            .get(&pane_id)
            .is_some_and(|s| s.active.is_none() && s.queued.is_none())
        {
            self.slots.remove(&pane_id);
        }
        promoted
    }

    /// Cancel any active or queued job for `pane_id` without waiting on a hung worker.
    pub fn cancel_slot(&mut self, pane_id: u64) {
        let Some(slot) = self.slots.get_mut(&pane_id) else {
            return;
        };
        if let Some((active_gen, active_cancel)) = slot.active.take() {
            active_cancel.store(true, Ordering::Relaxed);
            self.cancelled_in_flight.push((pane_id, active_gen));
        }
        if let Some((_, queued_cancel, _)) = slot.queued.take() {
            queued_cancel.store(true, Ordering::Relaxed);
        }
        self.slots.remove(&pane_id);
    }

    /// Cancel and retire slots belonging to panes that were closed (e.g. leaving split-pane mode),
    /// keeping any still-running cancelled workers counted against the queue-wide cap until they
    /// finish.
    pub fn retain_panes(&mut self, live_pane_ids: &[u64]) {
        let dead: Vec<u64> = self
            .slots
            .keys()
            .copied()
            .filter(|id| !live_pane_ids.contains(id))
            .collect();
        for pane_id in dead {
            self.cancel_slot(pane_id);
        }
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
        assert_eq!(cache.dims_for_render(&p1, false), Some((800, 600)));
        assert_eq!(cache.dims_for_render(&p2, false), None);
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
        assert_eq!(cache.dims_for_render(&p3, false), None);

        // After invalidation, an off-screen image cannot authorize a fresh decode before
        // revalidation, while an image already decoded on screen keeps its dims without flicker.
        assert_eq!(cache.dims_for_render(&p1, false), None);
        assert_eq!(cache.dims_for_render(&p1, true), Some((800, 600)));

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
        assert_eq!(cache.dims_for_render(&p1, false), Some((1024, 768)));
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

        // Leaving the folder clears verified so returning before re-probing cannot authorize a
        // fresh decode of a replacement file with stale dimensions.
        cache.set_wanted(Vec::new());
        cache.set_wanted(vec![pic.clone()]);
        assert_eq!(
            cache.dims_for_render(&pic, false),
            None,
            "returning off-screen image must wait for revalidation before fresh decode"
        );
        let recheck = cache.request(8).unwrap();
        assert!(cache.finish(&recheck, vec![ImageProbeOutcome::Unchanged(pic.clone())], HashSet::new));
        assert_eq!(cache.dims_for_render(&pic, false), Some((640, 480)));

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
        assert_eq!(
            cache.dims_for_render(&pic, true),
            None,
            "off-screen image was trimmed at LIMIT"
        );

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
        assert_eq!(cache.dims_for_render(&pic, false), Some((640, 480)));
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
        assert_eq!(cache.text_for(&a), None);
        assert_eq!(cache.text_for(&c), None);

        let req_c = cache.request().unwrap();
        assert_eq!(req_c.path, c);
        assert!(!cache.finish(&req_a, Some("dup".into())));
        assert!(cache.finish(&req_c, Some("fresh c".into())));
        assert_eq!(cache.text_for(&c), Some("fresh c"));
        assert_eq!(cache.text_for(&a), None, "text_for only serves the loaded path");
        assert!(cache.request().is_none());

        cache.set_wanted(None);
        assert_eq!(cache.text_for(&c), None);
        assert!(cache.request().is_none());
    }

    #[test]
    fn pane_load_queue_recovers_from_hung_read_and_caps_superseded_bursts() {
        let mut queue: PaneLoadQueue<&'static str> = PaneLoadQueue::default();
        let c1 = Arc::new(AtomicBool::new(false));
        let c2 = Arc::new(AtomicBool::new(false));
        let c3 = Arc::new(AtomicBool::new(false));
        let c4 = Arc::new(AtomicBool::new(false));
        let c5 = Arc::new(AtomicBool::new(false));
        let c6 = Arc::new(AtomicBool::new(false));

        // Gen 1 hangs on a slow/stalled mount. Navigating to gen 2 cancels gen 1 and starts
        // immediately so the pane is never stuck on "Loading…".
        assert_eq!(queue.enqueue(1, 1, c1.clone(), "hung1"), Some("hung1"));
        assert_eq!(queue.enqueue(1, 2, c2.clone(), "nav2"), Some("nav2"));
        assert!(c1.load(Ordering::Relaxed));
        assert!(!c2.load(Ordering::Relaxed));

        // Up to MAX_CANCELLED_IN_FLIGHT (3) cancelled loads may unwind while a fresh load starts.
        assert_eq!(queue.enqueue(1, 3, c3.clone(), "nav3"), Some("nav3"));
        assert!(c2.load(Ordering::Relaxed));
        assert_eq!(queue.enqueue(1, 4, c4.clone(), "nav4"), Some("nav4"));
        assert!(c3.load(Ordering::Relaxed));

        // Past the cancelled-worker cap, further rapid requests coalesce into one latest queued job.
        assert_eq!(queue.enqueue(1, 5, c5.clone(), "nav5"), None);
        assert!(c4.load(Ordering::Relaxed));
        assert_eq!(queue.enqueue(1, 6, c6.clone(), "nav6"), None);
        assert!(c5.load(Ordering::Relaxed));
        assert!(!c6.load(Ordering::Relaxed));

        // Finishing a non-existent generation does nothing; finishing any cancelled worker frees a
        // slot and immediately promotes the latest queued job (gen 6).
        assert!(queue.finish(1, 99).is_empty());
        assert_eq!(queue.finish(1, 1), vec!["nav6"]);
        assert!(queue.finish(1, 2).is_empty());
        assert!(queue.finish(1, 3).is_empty());
        assert!(queue.finish(1, 4).is_empty());
        assert!(queue.finish(1, 6).is_empty());

        // Closing a split pane keeps its still-running cancelled worker counted against the
        // queue-wide cap so repeated split/collapse cycles on a hung mount cannot flood the pool.
        for pane_id in 10..10 + MAX_CANCELLED_IN_FLIGHT as u64 {
            let c = Arc::new(AtomicBool::new(false));
            assert_eq!(queue.enqueue(pane_id, 1, c.clone(), "hung-split"), Some("hung-split"));
            queue.retain_panes(&[1]);
            assert!(c.load(Ordering::Relaxed));
        }
        // When both live panes wait with no active worker while the cap is full, freeing one
        // retired worker promotes BOTH live panes at once.
        let c_p1 = Arc::new(AtomicBool::new(false));
        let c_p2 = Arc::new(AtomicBool::new(false));
        assert_eq!(
            queue.enqueue(99, 1, c_p1, "pane99"),
            None,
            "retired hung split-pane workers remain counted until they finish"
        );
        assert_eq!(queue.enqueue(100, 1, c_p2, "pane100"), None);
        assert_eq!(queue.finish(10, 1), vec!["pane99", "pane100"]);

        // With three retired workers still hung, opening a new split pane while pane 99's active
        // load is running starts that split pane as soon as pane 99 finishes (reusing the freed
        // active worker slot without adding another cancelled worker).
        let c_retire = Arc::new(AtomicBool::new(false));
        assert_eq!(queue.enqueue(101, 1, c_retire, "retire"), Some("retire"));
        queue.retain_panes(&[99, 100]);
        let c_split = Arc::new(AtomicBool::new(false));
        assert_eq!(queue.enqueue(102, 1, c_split, "new-split"), None);
        assert_eq!(queue.finish(99, 1), vec!["new-split"]);
    }

    #[test]
    fn image_probe_set_wanted_invalidates_pending_paths_that_leave_and_return() {
        let mut img = ImageProbeCache::default();
        let pic = PathBuf::from("/grid/photo.webp");
        img.set_wanted(vec![pic.clone()]);
        let in_flight = img.request(8).unwrap();

        // User switches Grid -> List (pic leaves wanted) and back to Grid before in_flight returns.
        img.set_wanted(Vec::new());
        img.set_wanted(vec![pic.clone()]);

        // The stale in-flight batch must not mark pic verified when it completes.
        assert!(img.finish(
            &in_flight,
            vec![ImageProbeOutcome::Probed {
                path: pic.clone(),
                fingerprint: (1, 1, 10, None, 1, 0),
                dims: Some((64, 64)),
            }],
            HashSet::new,
        ));
        assert!(!img.is_verified(&pic));
        assert_eq!(img.dims_for_render(&pic, false), None);
        assert!(img.request(8).is_some(), "returning path must be freshly re-probed");
    }

    #[test]
    fn cache_abort_pending_prevents_panic_spin_loop_and_recovers_on_invalidate() {
        let mut cols = ColumnsCache::default();
        let a = PathBuf::from("/a");
        let b = PathBuf::from("/b");
        cols.set_wanted(vec![a.clone()]);
        let req = cols.request().unwrap();
        assert!(cols.request().is_none());
        cols.abort_pending(&req);
        assert!(cols.is_failed(&a));
        assert!(
            cols.request().is_none(),
            "panicked current-generation request must not respawn in a tight loop"
        );
        // Adding a new directory or invalidating resumes normally.
        cols.set_wanted(vec![a.clone(), b.clone()]);
        assert_eq!(cols.request().unwrap().dirs, vec![b]);
        cols.invalidate();
        assert!(!cols.is_failed(&a));

        let mut img = ImageProbeCache::default();
        let pic = PathBuf::from("/bad.png");
        let fp1 = (1, 10, 100, None, 1, 0);
        img.set_wanted(vec![pic.clone()]);
        let first = img.request(8).unwrap();
        assert!(img.finish(
            &first,
            vec![ImageProbeOutcome::Probed {
                path: pic.clone(),
                fingerprint: fp1,
                dims: Some((640, 480)),
            }],
            HashSet::new,
        ));
        assert_eq!(img.dims_for_render(&pic, false), Some((640, 480)));

        // Re-probing after unverify: if the worker panics, abort_pending must drop the stale
        // cached dimensions, flag stale_images, notify repaint, and avoid spin-looping.
        img.unverify(&pic);
        let ireq = img.request(8).unwrap();
        assert!(img.abort_pending(&ireq));
        assert!(img.request(8).is_none(), "panicked image batch must not spin-loop");
        assert_eq!(
            img.dims_for_render(&pic, false),
            None,
            "aborted re-probe must not reauthorize stale cached dimensions"
        );
        assert_eq!(img.take_stale_images(), HashSet::from([pic.clone()]));

        // Unverifying a path while a probe batch containing it is still running must prevent that
        // in-flight batch from marking it verified, forcing a fresh probe on the next request.
        img.invalidate();
        let in_flight = img.request(8).unwrap();
        img.unverify(&pic);
        assert!(img.finish(
            &in_flight,
            vec![ImageProbeOutcome::Unchanged(pic.clone())],
            HashSet::new
        ));
        assert!(!img.is_verified(&pic));
        let fresh = img.request(8).expect("path unverified mid-batch must be re-probed");
        assert_eq!(fresh.items, vec![(pic.clone(), None)]);

        let mut txt = TextPreviewCache::default();
        let doc = PathBuf::from("/bad.txt");
        txt.set_wanted(Some(&doc));
        let treq = txt.request().unwrap();
        txt.abort_pending(&treq);
        assert!(txt.request().is_none(), "panicked text preview must not spin-loop");
        assert_eq!(txt.text_for(&doc), None);
    }
}
