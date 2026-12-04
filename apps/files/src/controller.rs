// SPDX-License-Identifier: MIT
//! Pure-Rust application state coordinator and background job definitions for Files.
//!
//! All disk I/O, directory scanning, image-header probing, text preview loading, filesystem
//! mutations, and external process launches are modeled as typed `*Job` values executed off the UI
//! thread and applied back with generation checks. `Render::render()` only reads cached snapshots.

use crate::{
    cache::{ColumnsCache, ColumnsRequest, ImageProbeCache, ImageProbeRequest, TextPreviewCache, TextPreviewRequest},
    fs_model::{self, Entry, ImageProbeOutcome, SidebarEntry, SortField, SortOrder, archive},
    launcher::ExternalLauncher,
    state::{
        ClipboardOp, FileClipboard, ListingOptions, Location, Overlay, Pane, PromptMode, QuickPreviewContent,
        SavedState, ViewMode, load_location_cancellable,
    },
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

/// Maximum number of image headers probed per background batch so large folders stay responsive.
pub const IMAGE_PROBE_BATCH_SIZE: usize = 32;

const BUSY_MUTATION_ERROR: &str = "Wait for the current file operation to finish.";

// ── Background jobs & results ─────────────────────────────────────────────────

pub struct InitialOpenJob {
    pane_id: u64,
    generation: u64,
    initial_dir: PathBuf,
    home: PathBuf,
    listing: ListingOptions,
}

pub struct InitialOpenResult {
    pane_id: u64,
    generation: u64,
    start_dir: PathBuf,
    select_file: Option<PathBuf>,
    listing: ListingOptions,
    entries: Result<Vec<Entry>, String>,
}

impl InitialOpenResult {
    pub fn requested_archive(&self) -> Option<&Path> {
        self.select_file.as_deref().filter(|path| archive::supported(path))
    }
}

impl InitialOpenJob {
    pub fn run(self) -> InitialOpenResult {
        let (start_dir, select_file) = if self.initial_dir.is_dir() {
            (self.initial_dir.clone(), None)
        } else if let Some(parent) = self.initial_dir.parent().filter(|p| p.is_dir()) {
            let select = self.initial_dir.is_file().then(|| self.initial_dir.clone());
            (parent.to_path_buf(), select)
        } else {
            (self.home.clone(), None)
        };
        let entries = fs_model::read_directory(
            &start_dir,
            self.listing.show_hidden,
            self.listing.sort_field,
            self.listing.sort_order,
        );
        InitialOpenResult {
            pane_id: self.pane_id,
            generation: self.generation,
            start_dir,
            select_file,
            listing: self.listing,
            entries,
        }
    }
}

pub struct PaneLoadJob {
    pub pane_id: u64,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    location: Location,
    home: PathBuf,
    listing: ListingOptions,
}

pub struct PaneLoadResult {
    pub pane_id: u64,
    pub generation: u64,
    pub entries: Result<Vec<Entry>, String>,
}

impl PaneLoadJob {
    pub fn run(self) -> PaneLoadResult {
        let entries = load_location_cancellable(&self.location, &self.home, self.listing, &self.cancel);
        PaneLoadResult {
            pane_id: self.pane_id,
            generation: self.generation,
            entries,
        }
    }
}

pub struct SidebarLoadJob {
    generation: u64,
    home: PathBuf,
}

pub struct SidebarLoadResult {
    generation: u64,
    home_dirs: Vec<SidebarEntry>,
    drives: Vec<SidebarEntry>,
}

impl SidebarLoadJob {
    pub fn run(self) -> SidebarLoadResult {
        SidebarLoadResult {
            generation: self.generation,
            home_dirs: fs_model::home_folders(&self.home),
            drives: fs_model::drives(),
        }
    }
}

pub struct ReloadBatch {
    pub pane_jobs: Vec<PaneLoadJob>,
    pub sidebar_job: SidebarLoadJob,
}

pub struct PathResolveJob {
    pane_id: u64,
    generation: u64,
    raw: String,
    home: PathBuf,
    current: PathBuf,
}

pub enum PathResolveOutcome {
    Directory(PathBuf),
    File { parent: PathBuf, file: PathBuf },
    Missing(PathBuf),
}

pub struct PathResolveResult {
    pane_id: u64,
    generation: u64,
    outcome: PathResolveOutcome,
}

impl PathResolveJob {
    pub fn run(self) -> PathResolveResult {
        let resolved = fs_model::expand_path(&self.raw, &self.home, &self.current);
        let outcome = if resolved.is_dir() {
            PathResolveOutcome::Directory(resolved)
        } else if resolved.is_file() {
            if let Some(parent) = resolved.parent() {
                PathResolveOutcome::File {
                    parent: parent.to_path_buf(),
                    file: resolved,
                }
            } else {
                PathResolveOutcome::Missing(resolved)
            }
        } else {
            PathResolveOutcome::Missing(resolved)
        };
        PathResolveResult {
            pane_id: self.pane_id,
            generation: self.generation,
            outcome,
        }
    }
}

pub struct ColumnsJob {
    request: ColumnsRequest,
    listing: ListingOptions,
}

pub struct ColumnsResult {
    request: ColumnsRequest,
    results: Vec<(PathBuf, Result<Vec<Entry>, String>)>,
}

impl ColumnsJob {
    pub fn request(&self) -> ColumnsRequest {
        self.request.clone()
    }

    pub fn run(self) -> ColumnsResult {
        let results = self
            .request
            .dirs
            .iter()
            .map(|dir| {
                (
                    dir.clone(),
                    fs_model::read_directory(
                        dir,
                        self.listing.show_hidden,
                        self.listing.sort_field,
                        self.listing.sort_order,
                    ),
                )
            })
            .collect();
        ColumnsResult {
            request: self.request,
            results,
        }
    }
}

pub struct ImageProbeJob {
    request: ImageProbeRequest,
}

pub struct ImageProbeResult {
    request: ImageProbeRequest,
    outcomes: Vec<ImageProbeOutcome>,
}

impl ImageProbeJob {
    pub fn request(&self) -> ImageProbeRequest {
        self.request.clone()
    }

    pub fn run(self) -> ImageProbeResult {
        let outcomes = self
            .request
            .items
            .iter()
            .map(|(path, known)| fs_model::probe_image_with_fingerprint(path, *known))
            .collect();
        ImageProbeResult {
            request: self.request,
            outcomes,
        }
    }
}

pub struct TextPreviewJob {
    request: TextPreviewRequest,
}

pub struct TextPreviewResult {
    request: TextPreviewRequest,
    text: Option<String>,
}

impl TextPreviewJob {
    pub fn request(&self) -> TextPreviewRequest {
        self.request.clone()
    }

    pub fn run(self) -> TextPreviewResult {
        let text = fs_model::read_text_preview(&self.request.path, 4096, 14);
        TextPreviewResult {
            request: self.request,
            text,
        }
    }
}

pub struct QuickPreviewJob {
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    pub entry: Entry,
    show_hidden: bool,
}

pub struct QuickPreviewResult {
    generation: u64,
    path: PathBuf,
    text: Option<String>,
}

impl QuickPreviewResult {
    pub fn failed(generation: u64, path: PathBuf) -> Self {
        Self {
            generation,
            path,
            text: None,
        }
    }
}

impl QuickPreviewJob {
    pub fn run(self) -> QuickPreviewResult {
        let text = if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            None
        } else if self.entry.is_dir {
            fs_model::read_directory_cancellable(
                &self.entry.path,
                self.show_hidden,
                SortField::Name,
                SortOrder::Asc,
                &self.cancel,
            )
            .ok()
            .map(|items| fs_model::format_folder_preview(&items))
        } else if self.entry.is_previewable_text() {
            fs_model::read_text_preview(&self.entry.path, 65_536, 80)
        } else {
            None
        };
        QuickPreviewResult {
            generation: self.generation,
            path: self.entry.path,
            text,
        }
    }
}

enum LaunchKind {
    OpenFile(PathBuf),
    OpenTerminal(PathBuf),
}

pub struct LaunchJob {
    launcher: Arc<dyn ExternalLauncher>,
    kind: LaunchKind,
}

pub struct LaunchResult {
    status: Option<String>,
    error: Option<String>,
}

impl LaunchJob {
    pub fn run(self) -> LaunchResult {
        match self.kind {
            LaunchKind::OpenFile(path) => match self.launcher.open_file(&path) {
                Ok(()) => LaunchResult {
                    status: Some(format!(
                        "Opened {}",
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                    )),
                    error: None,
                },
                Err(e) => LaunchResult {
                    status: None,
                    error: Some(e),
                },
            },
            LaunchKind::OpenTerminal(dir) => match self.launcher.open_terminal(&dir) {
                Ok(()) => LaunchResult {
                    status: Some("Opened terminal".into()),
                    error: None,
                },
                Err(e) => LaunchResult {
                    status: None,
                    error: Some(e),
                },
            },
        }
    }
}

enum MutationKind {
    ReadClipboard {
        offer: crate::transfer::ClipboardOffer,
        revision: u64,
        dst_dir: PathBuf,
    },
    CopyPaths {
        sources: Vec<PathBuf>,
        dst_dir: PathBuf,
    },
    Archive {
        action: archive::Action,
        sources: Vec<PathBuf>,
        origin_generation: u64,
        progress: Arc<archive::Progress>,
    },
    MoveCuts {
        revision: u64,
        clips: Vec<FileClipboard>,
        dst_dir: PathBuf,
    },
    Duplicate {
        src: PathBuf,
    },
    Rename {
        src: PathBuf,
        new_name: String,
    },
    NewFolder {
        dir: PathBuf,
        name: String,
    },
    Trash {
        entry: Entry,
        trash_root: Option<PathBuf>,
    },
    Restore {
        entry: Entry,
        trash_root: Option<PathBuf>,
    },
    DeletePermanent {
        entry: Entry,
    },
}

pub struct MutationJob {
    pane_id: u64,
    kind: MutationKind,
    home: PathBuf,
}

pub struct MutationResult {
    pane_id: u64,
    status: Option<String>,
    error: Option<String>,
    prefer_select: Option<PathBuf>,
    open_extracted: Option<(u64, PathBuf)>,
    clear_clipboard_if_matches: Option<Vec<FileClipboard>>,
    pub spent_selection: Option<u64>,
}

impl MutationResult {
    fn ok(pane_id: u64, status: String, prefer_select: Option<PathBuf>) -> Self {
        Self {
            pane_id,
            status: Some(status),
            error: None,
            prefer_select,
            open_extracted: None,
            clear_clipboard_if_matches: None,
            spent_selection: None,
        }
    }

    fn err(pane_id: u64, error: String) -> Self {
        Self {
            pane_id,
            status: None,
            error: Some(error),
            prefer_select: None,
            open_extracted: None,
            clear_clipboard_if_matches: None,
            spent_selection: None,
        }
    }
}

fn copy_paths(pane_id: u64, sources: &[PathBuf], dst_dir: &Path) -> MutationResult {
    let count = sources.len();
    let mut last = None;
    for (copied, src) in sources.iter().enumerate() {
        match fs_model::copy_entry(src, dst_dir) {
            Ok(dest) => last = Some(dest),
            Err(err) => {
                return MutationResult::err(pane_id, format!("Copied {copied} of {count} items. {err}"));
            }
        }
    }
    let status = if count == 1 {
        format!(
            "Copied {}",
            last.as_deref()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy()
        )
    } else {
        format!("Copied {count} items")
    };
    MutationResult::ok(pane_id, status, last)
}

fn move_cuts(pane_id: u64, clips: Vec<FileClipboard>, dst_dir: &Path, revision: u64) -> MutationResult {
    let count = clips.len();
    let mut last = None;
    for (moved, clip) in clips.iter().enumerate() {
        let current = fs_model::item_identity(&clip.path);
        let outcome = if current.is_some() && clip.may_paste(current) {
            fs_model::move_entry(&clip.path, dst_dir).map_err(|failure| (failure.message, failure.copied))
        } else {
            Err((
                format!(
                    "“{}” is not what was cut any more. Cut it again to move it.",
                    clip.path.display()
                ),
                true,
            ))
        };
        match outcome {
            Ok(dest) => last = Some(dest),
            Err((error, spent)) => {
                let mut failure = MutationResult::err(pane_id, format!("Moved {moved} of {count} items. {error}"));
                if spent || moved > 0 {
                    failure.clear_clipboard_if_matches = Some(clips);
                    failure.spent_selection = Some(revision);
                }
                return failure;
            }
        }
    }
    let mut result = MutationResult::ok(
        pane_id,
        format!("Moved {count} {}", if count == 1 { "item" } else { "items" }),
        last,
    );
    result.spent_selection = Some(revision);
    result.clear_clipboard_if_matches = Some(clips);
    result
}

/// An external file manager provides paths only. Snapshot the entire list before moving
/// anything, then recheck each identity immediately before its move.
fn paste_external_cut(pane_id: u64, paths: Vec<PathBuf>, dst_dir: &Path, revision: u64) -> MutationResult {
    let mut clips = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(identity) = fs_model::item_identity(&path) else {
            return MutationResult::err(pane_id, format!("Could not find the cut item “{}”.", path.display()));
        };
        clips.push(FileClipboard {
            path,
            op: ClipboardOp::Cut,
            identity: Some(identity),
        });
    }
    move_cuts(pane_id, clips, dst_dir, revision)
}

impl MutationJob {
    pub fn run(self) -> MutationResult {
        let pane_id = self.pane_id;
        match self.kind {
            MutationKind::ReadClipboard {
                offer,
                revision,
                dst_dir,
            } => match offer.read() {
                Ok(crate::transfer::Transfer::Copy(sources)) => copy_paths(pane_id, &sources, &dst_dir),
                Ok(crate::transfer::Transfer::ExternalCut(paths)) => {
                    paste_external_cut(pane_id, paths, &dst_dir, revision)
                }
                Ok(crate::transfer::Transfer::Cut(clips)) => move_cuts(pane_id, clips, &dst_dir, revision),
                Err(error) => MutationResult::err(pane_id, error),
            },
            MutationKind::CopyPaths { sources, dst_dir } => copy_paths(pane_id, &sources, &dst_dir),
            MutationKind::MoveCuts {
                clips,
                dst_dir,
                revision,
            } => move_cuts(pane_id, clips, &dst_dir, revision),
            MutationKind::Archive {
                action,
                sources,
                progress,
                origin_generation,
            } => match archive::run(action, &sources, &progress) {
                Ok(output) => {
                    let verb = match action {
                        archive::Action::Extract => "Extracted to",
                        archive::Action::Compress(_) => "Created",
                    };
                    let status = format!("{verb} {}", fs_model::display_path(&output, &self.home));
                    if matches!(action, archive::Action::Extract) {
                        let mut result = MutationResult::ok(pane_id, status, None);
                        result.open_extracted = Some((origin_generation, output));
                        result
                    } else {
                        MutationResult::ok(pane_id, status, Some(output))
                    }
                }
                Err(error) => MutationResult::err(pane_id, error.to_string()),
            },
            MutationKind::Duplicate { src } => match fs_model::duplicate_entry(&src) {
                Ok(dup) => MutationResult::ok(
                    pane_id,
                    format!(
                        "Duplicated as “{}”",
                        dup.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    ),
                    Some(dup),
                ),
                Err(e) => MutationResult::err(pane_id, e),
            },
            MutationKind::Rename { src, new_name } => match fs_model::rename_entry(&src, &new_name) {
                Ok(new_path) => MutationResult::ok(
                    pane_id,
                    format!(
                        "Renamed to {}",
                        new_path.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    ),
                    Some(new_path),
                ),
                Err(e) => MutationResult::err(pane_id, e),
            },
            MutationKind::NewFolder { dir, name } => match fs_model::create_folder(&dir, &name) {
                Ok(created) => MutationResult::ok(
                    pane_id,
                    format!(
                        "Created folder {}",
                        created.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    ),
                    Some(created),
                ),
                Err(e) => MutationResult::err(pane_id, e),
            },
            MutationKind::Trash { entry, trash_root } => {
                let res = match trash_root {
                    Some(root) => fs_model::move_to_trash_in(&entry.path, &root),
                    None => fs_model::move_to_trash(&entry.path),
                };
                match res {
                    Ok(_) => MutationResult::ok(pane_id, format!("Moved “{}” to Trash", entry.name), None),
                    Err(e) => MutationResult::err(pane_id, e),
                }
            }
            MutationKind::Restore { entry, trash_root } => {
                let res = match trash_root {
                    Some(root) => fs_model::restore_from_trash_in(&entry.path, &root),
                    None => fs_model::restore_from_trash(&entry.path),
                };
                match res {
                    Ok(dst) => MutationResult::ok(
                        pane_id,
                        format!("Restored to {}", fs_model::display_path(&dst, &self.home)),
                        None,
                    ),
                    Err(e) => MutationResult::err(pane_id, e),
                }
            }
            MutationKind::DeletePermanent { entry } => {
                if let Some(expected) = entry.identity
                    && fs_model::item_identity(&entry.path) != Some(expected)
                {
                    return MutationResult::err(
                        pane_id,
                        format!(
                            "“{}” changed since it was listed; nothing was deleted. Check the item and try again.",
                            entry.name
                        ),
                    );
                }
                match fs_model::delete_permanently(&entry.path) {
                    Ok(()) => MutationResult::ok(pane_id, format!("Deleted “{}” permanently", entry.name), None),
                    Err(e) => MutationResult::err(pane_id, e),
                }
            }
        }
    }
}

pub enum OpenEntryAction {
    Navigate(PaneLoadJob),
    Mutation(MutationJob),
    Launch(LaunchJob),
    Busy,
}

pub enum PromptSubmitAction {
    None,
    ResolvePath(PathResolveJob),
    Navigate(PaneLoadJob),
    Mutation(MutationJob),
}

// ── Coordinator ───────────────────────────────────────────────────────────────

pub struct FilesController {
    pub home: PathBuf,
    pub saved: SavedState,
    pub sort_field: SortField,
    pub sort_order: SortOrder,
    pub panes: Vec<Pane>,
    pub active_pane: usize,
    next_pane_id: u64,
    pub home_dirs: Vec<SidebarEntry>,
    pub drives: Vec<SidebarEntry>,
    pub clipboard: Vec<FileClipboard>,
    pub prompt: Option<PromptMode>,
    pub prompt_pane: usize,
    pub overlay: Option<Overlay>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub columns_cache: ColumnsCache,
    pub image_probe: ImageProbeCache,
    pub inspector_preview: TextPreviewCache,
    pub grid_thumbnails: Vec<HashSet<PathBuf>>,
    images_on_screen: HashSet<PathBuf>,
    quick_preview_gen: u64,
    sidebar_gen: u64,
    path_resolve_gen: u64,
    initial_open_pending: Option<(u64, u64)>,
    pub active_operation: Option<&'static str>,
    pub archive_progress: Option<Arc<archive::Progress>>,
    pub quit_requested: bool,
    launcher: Arc<dyn ExternalLauncher>,
    trash_root_override: Option<PathBuf>,
}

impl FilesController {
    /// Construct the controller and return independent startup jobs for the primary pane and
    /// sidebar without doing any synchronous directory listing on the calling thread (so a hung
    /// sidebar mount never blocks the primary pane from opening).
    pub fn new(
        home: PathBuf,
        saved: SavedState,
        initial_dir: PathBuf,
        launcher: Arc<dyn ExternalLauncher>,
    ) -> (Self, InitialOpenJob, SidebarLoadJob) {
        let sort_field = SortField::Name;
        let sort_order = SortOrder::Asc;
        let mut primary = Pane::new(1, initial_dir.clone());
        let generation = primary.begin_reload(None);
        let sidebar_gen = 1;
        let listing = ListingOptions {
            show_hidden: saved.show_hidden,
            sort_field,
            sort_order,
        };

        let initial_job = InitialOpenJob {
            pane_id: primary.id,
            generation,
            initial_dir,
            home: home.clone(),
            listing,
        };
        let sidebar_job = SidebarLoadJob {
            generation: sidebar_gen,
            home: home.clone(),
        };

        let startup_error = saved
            .persist_blocked
            .then(|| "Saved preferences could not be loaded; existing file left unchanged.".to_string());

        let controller = Self {
            home,
            saved,
            sort_field,
            sort_order,
            panes: vec![primary],
            active_pane: 0,
            next_pane_id: 2,
            home_dirs: Vec::new(),
            drives: Vec::new(),
            clipboard: Vec::new(),
            prompt: None,
            prompt_pane: 0,
            overlay: None,
            status: None,
            error: startup_error,
            columns_cache: ColumnsCache::default(),
            image_probe: ImageProbeCache::default(),
            inspector_preview: TextPreviewCache::default(),
            grid_thumbnails: Vec::new(),
            images_on_screen: HashSet::new(),
            quick_preview_gen: 0,
            sidebar_gen,
            path_resolve_gen: 0,
            initial_open_pending: Some((initial_job.pane_id, initial_job.generation)),
            active_operation: None,
            archive_progress: None,
            quit_requested: false,
            launcher,
            trash_root_override: None,
        };
        (controller, initial_job, sidebar_job)
    }

    pub fn pane(&self) -> &Pane {
        &self.panes[self.active_pane]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.active_pane]
    }

    fn listing_options(&self) -> ListingOptions {
        ListingOptions {
            show_hidden: self.saved.show_hidden,
            sort_field: self.sort_field,
            sort_order: self.sort_order,
        }
    }

    pub fn clear_notices(&mut self) {
        self.status = None;
        self.error = None;
    }

    pub fn dismiss_overlay(&mut self) {
        if matches!(self.overlay, Some(Overlay::QuickPreview(_, _))) {
            self.quick_preview_gen = self.quick_preview_gen.wrapping_add(1);
        }
        self.overlay = None;
    }

    pub fn toggle_simple_overlay(&mut self, target: Overlay) {
        let same = matches!(
            (&self.overlay, &target),
            (Some(Overlay::ViewMenu), Overlay::ViewMenu)
                | (Some(Overlay::SortMenu), Overlay::SortMenu)
                | (Some(Overlay::Help), Overlay::Help)
        );
        self.dismiss_overlay();
        if !same {
            self.overlay = Some(target);
        }
    }

    pub fn show_confirm_delete(&mut self, entry: Entry) {
        self.dismiss_overlay();
        self.overlay = Some(Overlay::ConfirmDelete(entry));
    }

    pub fn show_context_menu(&mut self, entry: Entry) {
        self.dismiss_overlay();
        self.overlay = Some(Overlay::ContextMenu(entry));
    }

    pub fn begin_prompt(&mut self, mode: PromptMode) {
        self.dismiss_overlay();
        self.clear_notices();
        self.path_resolve_gen = self.path_resolve_gen.wrapping_add(1);
        self.prompt = Some(mode);
        self.prompt_pane = self.active_pane;
    }

    pub fn cancel_prompt(&mut self) -> bool {
        if self.prompt.take().is_some() {
            self.path_resolve_gen = self.path_resolve_gen.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn dismiss_notice(&mut self) {
        self.clipboard.clear();
        self.clear_notices();
    }

    pub fn unverify_offscreen_selected_image(&mut self) {
        if self.saved.show_inspector
            && let Some(entry) = self.pane().selected_entry()
            && entry.is_previewable_image()
            && !self.images_on_screen.contains(&entry.path)
        {
            let path = entry.path.clone();
            self.image_probe.unverify(&path);
        }
    }

    pub fn select_entry(&mut self, pane_idx: usize, row_idx: usize, toggle: bool, range: bool) {
        self.active_pane = pane_idx;
        self.dismiss_overlay();
        self.panes[pane_idx].select(row_idx, toggle, range);
        self.unverify_offscreen_selected_image();
    }

    pub fn open_context_menu_for(&mut self, pane_idx: usize, row_idx: usize, entry: Entry) {
        self.active_pane = pane_idx;
        if self.panes[pane_idx].is_selected(row_idx) {
            self.panes[pane_idx].selected = Some(row_idx);
        } else {
            self.panes[pane_idx].select(row_idx, false, false);
        }
        self.unverify_offscreen_selected_image();
        self.show_context_menu(entry);
    }

    pub fn activate_pane(&mut self, pane_idx: usize) {
        self.active_pane = pane_idx;
        self.unverify_offscreen_selected_image();
    }

    /// Apply the startup open result. Returns `(changed, follow_up_reload)` where
    /// `follow_up_reload` is `Some(job)` if sort order or hidden-file visibility changed while
    /// startup was still loading.
    pub fn apply_initial_open(&mut self, result: InitialOpenResult) -> (bool, Option<PaneLoadJob>) {
        if self.initial_open_pending == Some((result.pane_id, result.generation)) {
            self.initial_open_pending = None;
        }
        let current_listing = self.listing_options();
        let Some(idx) = self.panes.iter().position(|p| p.id == result.pane_id) else {
            return (false, None);
        };
        if self.panes[idx].load_generation != result.generation {
            return (false, None);
        }
        self.panes[idx].location = Location::Directory(result.start_dir);
        if !self.panes[idx].apply_load(result.generation, result.entries) {
            return (false, None);
        }
        let mut selected_target = false;
        if let Some(file) = &result.select_file
            && let Some(pos) = self.panes[idx].entries.iter().position(|e| &e.path == file)
        {
            self.panes[idx].selected = Some(pos);
            selected_target = true;
        }
        let follow_up = if result.listing != current_listing {
            // Once `select_file` is already selected in the pane, use KeepCurrent (`None`) so any
            // selection change the person makes while the follow-up reload runs is preserved.
            let prefer = if selected_target { None } else { result.select_file };
            let next_gen = self.panes[idx].begin_reload(prefer);
            Some(self.pane_load_job(&self.panes[idx], next_gen))
        } else {
            None
        };
        (true, follow_up)
    }

    pub fn recover_initial_open_panic(&mut self) {
        if let Some((pane_id, generation)) = self.initial_open_pending.take()
            && let Some(pane) = self.panes.iter_mut().find(|p| p.id == pane_id)
        {
            pane.apply_load(generation, Err("Failed to open initial folder.".into()));
        }
    }

    fn pane_load_job(&self, pane: &Pane, generation: u64) -> PaneLoadJob {
        PaneLoadJob {
            pane_id: pane.id,
            generation,
            cancel: Arc::new(AtomicBool::new(false)),
            location: pane.location.clone(),
            home: self.home.clone(),
            listing: self.listing_options(),
        }
    }

    fn finish_history_nav(&mut self, generation: u64) -> PaneLoadJob {
        if self.initial_open_pending.is_some_and(|(id, _)| id == self.pane().id) {
            self.initial_open_pending = None;
        }
        self.dismiss_overlay();
        self.prompt = None;
        self.path_resolve_gen = self.path_resolve_gen.wrapping_add(1);
        self.pane_load_job(self.pane(), generation)
    }

    pub fn navigate_active(&mut self, target: Location, select_path: Option<PathBuf>) -> PaneLoadJob {
        self.clear_notices();
        let generation = self.pane_mut().navigate(target, select_path);
        self.finish_history_nav(generation)
    }

    pub fn go_back(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_back()?;
        Some(self.finish_history_nav(generation))
    }

    pub fn go_forward(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_forward()?;
        Some(self.finish_history_nav(generation))
    }

    pub fn go_up(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_up()?;
        Some(self.finish_history_nav(generation))
    }

    pub fn reload_all(&mut self, prefer_select: Option<PathBuf>) -> ReloadBatch {
        let target = prefer_select.map(|path| (self.pane().id, path));
        self.reload_all_targeting(target)
    }

    fn reload_all_targeting(&mut self, target: Option<(u64, PathBuf)>) -> ReloadBatch {
        let mut pane_jobs = Vec::with_capacity(self.panes.len());
        let home = self.home.clone();
        let listing = self.listing_options();
        let initial_pending = self.initial_open_pending;
        for pane in &mut self.panes {
            // Do not supersede startup's InitialOpenJob (which resolves a file CLI argument to
            // its parent directory and initial selection) with a raw directory read. Explicit
            // navigation still clears `initial_open_pending` and recovers if startup hangs.
            if initial_pending == Some((pane.id, pane.load_generation)) {
                continue;
            }
            let pick = target.as_ref().and_then(|(pane_id, path)| {
                let matches_pane = pane.id == *pane_id;
                let matches_location = match &pane.location {
                    Location::Directory(dir) => Some(dir.as_path()) == path.parent(),
                    Location::Search { root, .. } => path.starts_with(root),
                    Location::Recents | Location::Trash => false,
                };
                (matches_pane && matches_location).then(|| path.clone())
            });
            let generation = pane.begin_reload(pick);
            pane_jobs.push(PaneLoadJob {
                pane_id: pane.id,
                generation,
                cancel: Arc::new(AtomicBool::new(false)),
                location: pane.location.clone(),
                home: home.clone(),
                listing,
            });
        }
        self.sidebar_gen = self.sidebar_gen.wrapping_add(1);
        let sidebar_job = SidebarLoadJob {
            generation: self.sidebar_gen,
            home: self.home.clone(),
        };
        self.columns_cache.invalidate();
        self.image_probe.invalidate();
        self.inspector_preview.invalidate();
        ReloadBatch { pane_jobs, sidebar_job }
    }

    pub fn apply_pane_load(&mut self, result: PaneLoadResult) -> bool {
        let Some(idx) = self.panes.iter().position(|p| p.id == result.pane_id) else {
            return false;
        };
        if !self.panes[idx].apply_load(result.generation, result.entries) {
            return false;
        }
        // Any previewable image in the newly loaded pane that is not already decoded on screen
        // must be re-probed before it can be newly admitted to Grid thumbnails, Inspector, or
        // Quick Preview (e.g. an over-budget tile from another pane that now fits this pane).
        let to_unverify: Vec<PathBuf> = self.panes[idx]
            .entries
            .iter()
            .filter(|e| e.is_previewable_image() && !self.images_on_screen.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();
        for path in to_unverify {
            self.image_probe.unverify(&path);
        }
        true
    }

    pub fn apply_sidebar_load(&mut self, result: SidebarLoadResult) -> bool {
        if result.generation != self.sidebar_gen {
            return false;
        }
        self.home_dirs = result.home_dirs;
        self.drives = result.drives;
        true
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) -> SavedState {
        self.saved.view_mode = mode;
        self.dismiss_overlay();
        self.saved.clone()
    }

    pub fn set_sort(&mut self, field: SortField) -> ReloadBatch {
        if self.sort_field == field {
            self.sort_order = self.sort_order.toggle();
        } else {
            self.sort_field = field;
            self.sort_order = match field {
                SortField::Modified | SortField::Size => SortOrder::Desc,
                SortField::Name | SortField::Kind => SortOrder::Asc,
            };
        }
        self.reload_all(None)
    }

    pub fn toggle_hidden(&mut self) -> (SavedState, ReloadBatch) {
        self.saved.show_hidden = !self.saved.show_hidden;
        let snapshot = self.saved.clone();
        let batch = self.reload_all(None);
        (snapshot, batch)
    }

    pub fn toggle_inspector(&mut self) -> SavedState {
        self.saved.show_inspector = !self.saved.show_inspector;
        if self.saved.show_inspector {
            self.unverify_offscreen_selected_image();
        }
        self.saved.clone()
    }

    /// Toggle split-pane mode. Returns `Some(PaneLoadJob)` when a second pane was created.
    pub fn toggle_split(&mut self) -> Option<PaneLoadJob> {
        if self.panes.len() > 1 {
            let keep = self.panes.remove(self.active_pane);
            self.panes = vec![keep];
            self.active_pane = 0;
            None
        } else {
            let dir = self
                .pane()
                .location
                .directory()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.home.clone());
            let id = self.next_pane_id;
            self.next_pane_id += 1;
            let mut second = Pane::new(id, dir);
            let generation = second.begin_reload(None);
            let job = self.pane_load_job(&second, generation);
            self.panes.push(second);
            self.active_pane = 1;
            Some(job)
        }
    }

    pub fn toggle_pin_current(&mut self, target_dir: Option<PathBuf>) -> Option<SavedState> {
        let dir = target_dir.or_else(|| {
            self.pane()
                .selected_entry()
                .filter(|e| e.is_dir)
                .map(|e| e.path.clone())
                .or_else(|| self.pane().location.directory().map(Path::to_path_buf))
        })?;
        let pinned = match self.saved.try_toggle_pin(&dir) {
            Ok(pinned) => pinned,
            Err(err) => {
                self.status = None;
                self.error = Some(err);
                return None;
            }
        };
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("folder");
        self.error = None;
        self.status = Some(if pinned {
            format!("Pinned “{name}”")
        } else {
            format!("Unpinned “{name}”")
        });
        Some(self.saved.clone())
    }

    /// Keep the identities from the listing so a replacement cannot become part of a cut.
    fn put_on_clipboard(&mut self, entry: Entry, op: ClipboardOp) -> bool {
        if op == ClipboardOp::Cut && self.pane().location.is_trash() {
            return false;
        }
        let pane = self.pane();
        let selected = pane.selected_entries();
        let entries = if selected.iter().any(|other| other.path == entry.path) {
            selected
        } else {
            vec![&entry]
        };
        self.clipboard = entries
            .into_iter()
            .map(|item| FileClipboard {
                op,
                path: item.path.clone(),
                identity: item.identity,
            })
            .collect();
        true
    }

    pub fn copy_entry(&mut self, entry: Entry) {
        self.put_on_clipboard(entry, ClipboardOp::Copy);
    }

    pub fn copy_selected(&mut self) -> bool {
        self.pane()
            .selected_entry()
            .cloned()
            .is_some_and(|entry| self.put_on_clipboard(entry, ClipboardOp::Copy))
    }

    pub fn cut_entry(&mut self, entry: Entry) -> bool {
        self.put_on_clipboard(entry, ClipboardOp::Cut)
    }

    pub fn cut_selected(&mut self) -> bool {
        self.pane()
            .selected_entry()
            .cloned()
            .is_some_and(|entry| self.cut_entry(entry))
    }

    /// Ask whether the app may quit now. Returns `true` if no file mutation or preference save is
    /// in flight; otherwise records a deferred quit so closing completes as soon as the active
    /// writes finish.
    pub fn request_quit(&mut self, save_pending: bool) -> bool {
        if self.active_operation.is_none() && !save_pending {
            return true;
        }
        self.quit_requested = true;
        if self.active_operation.is_some() {
            self.active_operation = Some("Finishing current file operation before closing…");
        }
        false
    }

    pub fn should_finish_quit(&self, save_pending: bool) -> bool {
        self.quit_requested && self.active_operation.is_none() && !save_pending
    }

    /// Recover from a panicked mutation worker, returning a reload batch (unless quitting) because
    /// the disk may already have changed partway through the operation.
    pub fn recover_mutation_panic(&mut self) -> Option<ReloadBatch> {
        self.active_operation = None;
        self.archive_progress = None;
        self.status = None;
        self.error = Some("The file operation failed unexpectedly.".into());
        (!self.quit_requested).then(|| self.reload_all(None))
    }

    fn begin_mutation(&mut self, pending_status: &'static str, kind: MutationKind) -> Option<MutationJob> {
        if self.quit_requested {
            self.error = Some("Closing after the current file operation finishes.".into());
            return None;
        }
        if self.active_operation.is_some() {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        self.clear_notices();
        self.active_operation = Some(pending_status);
        Some(MutationJob {
            pane_id: self.pane().id,
            kind,
            home: self.home.clone(),
        })
    }

    pub fn start_copy_paths(&mut self, sources: &[PathBuf], dst_dir: PathBuf) -> Option<MutationJob> {
        if sources.is_empty() {
            return None;
        }
        if sources.iter().any(|src| !src.is_absolute()) {
            self.error = Some("Only local files with absolute paths can be copied.".into());
            return None;
        }
        self.begin_mutation(
            "Copying…",
            MutationKind::CopyPaths {
                sources: sources.to_vec(),
                dst_dir,
            },
        )
    }

    pub fn start_clipboard_read(
        &mut self,
        offer: crate::transfer::ClipboardOffer,
        revision: u64,
    ) -> Option<MutationJob> {
        let Some(dst_dir) = self.pane().location.directory().map(Path::to_path_buf) else {
            self.error = Some("Switch to a folder to paste here.".into());
            return None;
        };
        self.begin_mutation(
            "Pasting…",
            MutationKind::ReadClipboard {
                offer,
                revision,
                dst_dir,
            },
        )
    }

    pub fn start_paste(&mut self, revision: u64) -> Option<MutationJob> {
        let op = self.clipboard.first()?.op;
        if self.active_operation.is_some() {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        let Some(dst_dir) = self.pane().location.directory().map(Path::to_path_buf) else {
            self.error = Some("Switch to a folder to paste here.".into());
            return None;
        };
        if op == ClipboardOp::Copy {
            let sources = self.clipboard.iter().map(|clip| clip.path.clone()).collect();
            return self.begin_mutation("Copying…", MutationKind::CopyPaths { sources, dst_dir });
        }
        self.begin_mutation(
            "Moving…",
            MutationKind::MoveCuts {
                revision,
                clips: self.clipboard.clone(),
                dst_dir,
            },
        )
    }

    pub fn start_archive(&mut self, action: archive::Action, sources: Vec<PathBuf>) -> Option<MutationJob> {
        if self.pane().location.is_trash() || sources.is_empty() {
            return None;
        }
        let progress = Arc::new(archive::Progress::default());
        let label = match action {
            archive::Action::Extract => "Extracting…",
            archive::Action::Compress(_) => "Compressing…",
        };
        let job = self.begin_mutation(
            label,
            MutationKind::Archive {
                action,
                sources,
                origin_generation: self.pane().load_generation,
                progress: progress.clone(),
            },
        )?;
        self.archive_progress = Some(progress);
        Some(job)
    }

    pub fn start_duplicate_entry(&mut self, entry: Entry) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            return None;
        }
        self.begin_mutation("Duplicating…", MutationKind::Duplicate { src: entry.path })
    }

    pub fn start_duplicate(&mut self) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            return None;
        }
        let entry = self.pane().selected_entry().cloned()?;
        self.start_duplicate_entry(entry)
    }

    pub fn start_trash(&mut self, entry: Entry) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            self.clear_notices();
            self.show_confirm_delete(entry);
            return None;
        }
        let trash_root = self.trash_root_override.clone();
        self.begin_mutation("Moving to Trash…", MutationKind::Trash { entry, trash_root })
    }

    pub fn start_restore(&mut self, entry: Entry) -> Option<MutationJob> {
        let trash_root = self.trash_root_override.clone();
        self.begin_mutation("Restoring…", MutationKind::Restore { entry, trash_root })
    }

    pub fn start_delete_permanent(&mut self, entry: Entry) -> Option<MutationJob> {
        if self.quit_requested {
            self.error = Some("Closing after the current file operation finishes.".into());
            return None;
        }
        if self.active_operation.is_some() {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        self.dismiss_overlay();
        self.begin_mutation("Deleting…", MutationKind::DeletePermanent { entry })
    }

    pub fn apply_mutation_result(&mut self, result: MutationResult) -> Option<ReloadBatch> {
        self.active_operation = None;
        self.archive_progress = None;
        if let Some(spent) = result.clear_clipboard_if_matches
            && self.clipboard == spent
        {
            self.clipboard.clear();
        }
        self.status = result.status;
        self.error = result.error;
        if !self.quit_requested {
            if let Some((generation, path)) = result.open_extracted
                && let Some(pane) = self
                    .panes
                    .iter_mut()
                    .find(|p| p.id == result.pane_id && p.load_generation == generation)
            {
                pane.navigate(Location::Directory(path), None);
            }
            let target = result.prefer_select.map(|path| (result.pane_id, path));
            Some(self.reload_all_targeting(target))
        } else {
            None
        }
    }

    pub fn submit_prompt(&mut self, value: String) -> PromptSubmitAction {
        if matches!(self.prompt, Some(PromptMode::Rename(_) | PromptMode::NewFolder(_)))
            && self.active_operation.is_some()
        {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return PromptSubmitAction::None;
        }
        let Some(mode) = self.prompt.take() else {
            return PromptSubmitAction::None;
        };
        match mode {
            PromptMode::Path => {
                let current = self
                    .pane()
                    .location
                    .directory()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.home.clone());
                self.path_resolve_gen = self.path_resolve_gen.wrapping_add(1);
                PromptSubmitAction::ResolvePath(PathResolveJob {
                    pane_id: self.pane().id,
                    generation: self.path_resolve_gen,
                    raw: value,
                    home: self.home.clone(),
                    current,
                })
            }
            PromptMode::Search => {
                let q = value.trim().to_string();
                let root = self
                    .pane()
                    .location
                    .directory()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.home.clone());
                let target = if q.is_empty() {
                    Location::Directory(root)
                } else {
                    Location::Search { root, query: q }
                };
                PromptSubmitAction::Navigate(self.navigate_active(target, None))
            }
            PromptMode::Rename(src) => {
                match self.begin_mutation("Renaming…", MutationKind::Rename { src, new_name: value }) {
                    Some(job) => PromptSubmitAction::Mutation(job),
                    None => PromptSubmitAction::None,
                }
            }
            PromptMode::NewFolder(dir) => {
                match self.begin_mutation("Creating folder…", MutationKind::NewFolder { dir, name: value }) {
                    Some(job) => PromptSubmitAction::Mutation(job),
                    None => PromptSubmitAction::None,
                }
            }
        }
    }

    pub fn apply_path_resolve(&mut self, result: PathResolveResult) -> Option<PaneLoadJob> {
        if result.generation != self.path_resolve_gen || result.pane_id != self.pane().id || self.prompt.is_some() {
            return None;
        }
        match result.outcome {
            PathResolveOutcome::Directory(dir) => Some(self.navigate_active(Location::Directory(dir), None)),
            PathResolveOutcome::File { parent, file } => {
                Some(self.navigate_active(Location::Directory(parent), Some(file)))
            }
            PathResolveOutcome::Missing(resolved) => {
                self.error = Some(format!("Path does not exist: {}", resolved.display()));
                None
            }
        }
    }

    pub fn open_entry(&mut self, entry: Entry) -> OpenEntryAction {
        if self.pane().location.is_trash() {
            return match self.start_restore(entry) {
                Some(job) => OpenEntryAction::Mutation(job),
                None => OpenEntryAction::Busy,
            };
        }
        if entry.is_dir {
            OpenEntryAction::Navigate(self.navigate_active(Location::Directory(entry.path), None))
        } else {
            self.clear_notices();
            OpenEntryAction::Launch(LaunchJob {
                launcher: Arc::clone(&self.launcher),
                kind: LaunchKind::OpenFile(entry.path),
            })
        }
    }

    pub fn open_terminal_here(&mut self) -> LaunchJob {
        let dir = self
            .pane()
            .location
            .directory()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.home.clone());
        self.clear_notices();
        LaunchJob {
            launcher: Arc::clone(&self.launcher),
            kind: LaunchKind::OpenTerminal(dir),
        }
    }

    pub fn apply_launch_result(&mut self, result: LaunchResult) {
        self.status = result.status;
        self.error = result.error;
    }

    pub fn toggle_quick_preview(&mut self) -> Option<QuickPreviewJob> {
        let entry = match &self.overlay {
            Some(Overlay::QuickPreview(_, _)) => {
                self.dismiss_overlay();
                return None;
            }
            // Space while a context menu is open previews the menu's captured entry, not active
            // selection (which could have changed if a refresh removed the original item).
            Some(Overlay::ContextMenu(entry)) => entry.clone(),
            _ => self.pane().selected_entry().cloned()?,
        };
        self.open_quick_preview_for(entry)
    }

    pub fn open_quick_preview_for(&mut self, entry: Entry) -> Option<QuickPreviewJob> {
        // An image not currently decoded on screen (for example an over-budget Grid tile) must be
        // re-probed before Quick Preview authorizes a fresh GPUI decode.
        if entry.is_previewable_image() && !self.images_on_screen.contains(&entry.path) {
            self.image_probe.unverify(&entry.path);
        }
        let needs_text_load = entry.is_dir || entry.is_previewable_text();
        if needs_text_load {
            self.quick_preview_gen = self.quick_preview_gen.wrapping_add(1);
            self.overlay = Some(Overlay::QuickPreview(entry.clone(), QuickPreviewContent::Loading));
            Some(QuickPreviewJob {
                generation: self.quick_preview_gen,
                cancel: Arc::new(AtomicBool::new(false)),
                entry,
                show_hidden: self.saved.show_hidden,
            })
        } else {
            self.overlay = Some(Overlay::QuickPreview(entry, QuickPreviewContent::Ready(None)));
            None
        }
    }

    pub fn apply_quick_preview_result(&mut self, result: QuickPreviewResult) -> bool {
        if result.generation != self.quick_preview_gen {
            return false;
        }
        if let Some(Overlay::QuickPreview(entry, content)) = &mut self.overlay
            && entry.path == result.path
        {
            *content = QuickPreviewContent::Ready(result.text);
            return true;
        }
        false
    }

    // ── Async cache synchronization (zero disk I/O on UI thread) ──────────────

    pub fn sync_columns_job(&mut self) -> Option<ColumnsJob> {
        if self.saved.view_mode != ViewMode::Columns {
            self.columns_cache.set_wanted(Vec::new());
            return None;
        }
        let mut wanted = Vec::new();
        for pane in &self.panes {
            if let Location::Directory(current_dir) = &pane.location {
                wanted.extend(fs_model::miller_ancestors(current_dir, &self.home));
                if let Some(sel) = pane.selected_entry().filter(|e| e.is_dir) {
                    wanted.push(sel.path.clone());
                }
            }
        }
        self.columns_cache.set_wanted(wanted);
        let request = self.columns_cache.request()?;
        Some(ColumnsJob {
            request,
            listing: self.listing_options(),
        })
    }

    pub fn apply_columns_result(&mut self, result: ColumnsResult) -> bool {
        self.columns_cache.finish(&result.request, result.results)
    }

    pub fn sync_image_probe_job(&mut self) -> Option<ImageProbeJob> {
        let mut wanted = Vec::new();
        // Prioritize visible QuickPreview and Inspector images ahead of Grid thumbnails.
        if let Some(Overlay::QuickPreview(entry, _)) = &self.overlay
            && entry.is_previewable_image()
        {
            wanted.push(entry.path.clone());
        }
        if self.saved.show_inspector
            && let Some(entry) = self.pane().selected_entry()
            && entry.is_previewable_image()
        {
            wanted.push(entry.path.clone());
        }
        if self.saved.view_mode == ViewMode::Grid {
            for pane in &self.panes {
                for entry in &pane.entries {
                    if entry.is_previewable_image() {
                        wanted.push(entry.path.clone());
                    }
                }
            }
        }
        self.image_probe.set_wanted(wanted);
        let request = self.image_probe.request(IMAGE_PROBE_BATCH_SIZE)?;
        Some(ImageProbeJob { request })
    }

    pub fn apply_image_probe_result(&mut self, result: ImageProbeResult) -> bool {
        let panes = &self.panes;
        self.image_probe.finish(&result.request, result.outcomes, || {
            panes
                .iter()
                .flat_map(|pane| pane.entries.iter().map(|e| e.path.clone()))
                .collect()
        })
    }

    pub fn sync_inspector_preview_job(&mut self) -> Option<TextPreviewJob> {
        let target = if self.saved.show_inspector {
            self.pane()
                .selected_entry()
                .filter(|e| e.is_previewable_text())
                .map(|e| e.path.clone())
        } else {
            None
        };
        self.inspector_preview.set_wanted(target.as_deref());
        let request = self.inspector_preview.request()?;
        Some(TextPreviewJob { request })
    }

    pub fn apply_inspector_preview_result(&mut self, result: TextPreviewResult) -> bool {
        self.inspector_preview.finish(&result.request, result.text)
    }

    // ── Pure in-memory read helpers for Render::render() ──────────────────────

    /// Pure in-memory check whether the inspector or quick preview may decode this image.
    pub fn can_preview_image(&self, entry: &Entry) -> bool {
        entry.is_previewable_image()
            && self
                .image_probe
                .dims_for_render(&entry.path, self.images_on_screen.contains(&entry.path))
                .is_some_and(fs_model::fits_preview)
    }

    /// Pure in-memory computation of images shown this frame (Grid thumbnails within budget +
    /// inspector + quick preview). Off-screen images require a verified probe before starting a
    /// fresh decode; images already decoded on screen (and not flagged stale) keep their cached
    /// dimensions across an in-place reload to avoid flicker.
    fn images_to_show_excluding(&self, stale: &HashSet<PathBuf>) -> (HashSet<PathBuf>, Vec<HashSet<PathBuf>>) {
        let dims_for = |path: &Path| {
            let already_on_screen = self.images_on_screen.contains(path) && !stale.contains(path);
            self.image_probe.dims_for_render(path, already_on_screen)
        };
        let mut shown = HashSet::new();
        let mut grid = vec![HashSet::new(); self.panes.len()];
        if self.saved.view_mode == ViewMode::Grid {
            for (pane, thumbnails) in self.panes.iter().zip(&mut grid) {
                let chosen = fs_model::thumbnail_choices(&pane.entries, fs_model::THUMBNAIL_BUDGET_PIXELS, |e| {
                    dims_for(&e.path)
                });
                thumbnails.extend(
                    pane.entries
                        .iter()
                        .zip(chosen)
                        .filter(|(_, chosen)| *chosen)
                        .map(|(entry, _)| entry.path.clone()),
                );
                shown.extend(thumbnails.iter().cloned());
            }
        }
        if self.saved.show_inspector
            && let Some(entry) = self.pane().selected_entry()
            && entry.is_previewable_image()
            && dims_for(&entry.path).is_some_and(fs_model::fits_preview)
        {
            shown.insert(entry.path.clone());
        }
        if let Some(Overlay::QuickPreview(entry, _)) = &self.overlay
            && entry.is_previewable_image()
            && dims_for(&entry.path).is_some_and(fs_model::fits_preview)
        {
            shown.insert(entry.path.clone());
        }
        (shown, grid)
    }

    /// Pure in-memory update of on-screen image tracking; returns the decoded images GPUI should
    /// release for this frame.
    pub fn plan_image_release(&mut self) -> HashSet<PathBuf> {
        let stale = self.image_probe.take_stale_images();
        let (shown, grid) = self.images_to_show_excluding(&stale);
        self.grid_thumbnails = grid;
        let release = fs_model::images_to_release(&self.images_on_screen, &shown, &stale);
        self.images_on_screen = shown;
        release
    }

    #[cfg(test)]
    pub(crate) fn set_trash_root_override(&mut self, trash: PathBuf) {
        self.trash_root_override = Some(trash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum LaunchCall {
        File(PathBuf),
        Terminal(PathBuf),
    }

    struct MockLauncher {
        calls: Mutex<Vec<LaunchCall>>,
        fail_with: Option<String>,
    }

    impl MockLauncher {
        fn ok() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                fail_with: None,
            })
        }

        fn failing(msg: &str) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                fail_with: Some(msg.to_string()),
            })
        }

        fn calls(&self) -> Vec<LaunchCall> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ExternalLauncher for MockLauncher {
        fn open_file(&self, path: &Path) -> Result<(), String> {
            self.calls.lock().unwrap().push(LaunchCall::File(path.to_path_buf()));
            match &self.fail_with {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }

        fn open_terminal(&self, dir: &Path) -> Result<(), String> {
            self.calls.lock().unwrap().push(LaunchCall::Terminal(dir.to_path_buf()));
            match &self.fail_with {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("crowbaros-files-ctrl-{}-{id}-{label}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn drain_reload(ctrl: &mut FilesController, batch: ReloadBatch) {
        for job in batch.pane_jobs {
            let res = job.run();
            ctrl.apply_pane_load(res);
        }
        let s = batch.sidebar_job.run();
        ctrl.apply_sidebar_load(s);
    }

    #[test]
    fn external_launcher_seam_opens_files_and_terminals_without_spawning_processes() {
        let dir = TempDir::new("launcher");
        let note = dir.path().join("readme.txt");
        fs::write(&note, "hello").unwrap();

        let launcher = MockLauncher::ok();
        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            launcher.clone(),
        );
        assert!(ctrl.apply_initial_open(init.run()).0);
        let entry = ctrl.pane().selected_entry().unwrap().clone();

        let launch_job = match ctrl.open_entry(entry) {
            OpenEntryAction::Launch(job) => job,
            _ => panic!("expected external launch for regular file"),
        };
        ctrl.apply_launch_result(launch_job.run());
        assert_eq!(ctrl.status.as_deref(), Some("Opened readme.txt"));
        assert_eq!(ctrl.error, None);

        let term_job = ctrl.open_terminal_here();
        ctrl.apply_launch_result(term_job.run());
        assert_eq!(ctrl.status.as_deref(), Some("Opened terminal"));
        assert_eq!(
            launcher.calls(),
            vec![LaunchCall::File(note), LaunchCall::Terminal(dir.path().to_path_buf()),]
        );

        // Failure path propagates launcher error to controller error notice.
        let failing = MockLauncher::failing("xdg-open missing");
        let (mut ctrl_err, init_err, _sidebar_err) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            failing,
        );
        ctrl_err.apply_initial_open(init_err.run());
        let job = ctrl_err.open_terminal_here();
        ctrl_err.apply_launch_result(job.run());
        assert_eq!(ctrl_err.error.as_deref(), Some("xdg-open missing"));
    }

    #[test]
    fn two_files_controllers_transfer_a_cut_and_refuse_a_replacement() {
        use crate::transfer::{FILES_CUT, offer};
        let dir = TempDir::new("two-windows");
        let destination = dir.path().join("target");
        fs::create_dir(&destination).unwrap();
        let source = dir.path().join("example");
        fs::write(&source, "original").unwrap();
        let window = |path: &Path| {
            let (mut ctrl, init, _) = FilesController::new(
                dir.path().into(),
                SavedState::default(),
                path.into(),
                MockLauncher::ok(),
            );
            ctrl.apply_initial_open(init.run());
            ctrl
        };
        let mut from = window(&source);
        let mut to = window(&destination);
        assert!(from.cut_selected());
        let item = offer(&from.clipboard);
        let bytes = item
            .into_entries()
            .find_map(|e| match e {
                gpui::ClipboardEntry::Mime(FILES_CUT, data) => Some(data),
                _ => None,
            })
            .unwrap();
        let paste = |ctrl: &mut FilesController| {
            let stream = Box::new(std::io::Cursor::new(bytes.clone()));
            let job = ctrl
                .start_clipboard_read(
                    crate::transfer::ClipboardOffer {
                        mime: FILES_CUT,
                        data: stream,
                        kde_marker: None,
                    },
                    1,
                )
                .unwrap();
            let reload = ctrl.apply_mutation_result(job.run()).unwrap();
            drain_reload(ctrl, reload);
        };
        paste(&mut to);
        assert!(!source.exists());
        assert_eq!(fs::read(destination.join("example")).unwrap(), b"original");
        fs::write(&source, "replacement").unwrap();
        paste(&mut to);
        assert!(to.error.as_ref().unwrap().contains("not what was cut"));
        assert_eq!(fs::read(&source).unwrap(), b"replacement");
    }

    #[test]
    fn external_cut_validates_the_whole_batch_then_moves_under_free_names() {
        let dir = TempDir::new("external-cut");
        let destination = dir.path().join("destination");
        fs::create_dir(&destination).unwrap();
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        fs::write(&one, b"first").unwrap();
        fs::write(destination.join("two"), b"occupied").unwrap();
        let paste = || paste_external_cut(3, vec![one.clone(), two.clone()], &destination, 42);
        let missing = paste();
        assert!(missing.error.is_some());
        assert_eq!(missing.spent_selection, None);
        assert!(one.exists());
        fs::write(&two, b"second").unwrap();
        let done = paste();
        assert_eq!(done.error, None);
        assert_eq!(done.spent_selection, Some(42));
        assert!(!one.exists() && !two.exists());
        assert_eq!(fs::read(destination.join("one")).unwrap(), b"first");
        assert_eq!(fs::read(destination.join("two (copy)")).unwrap(), b"second");
        assert_eq!(fs::read(destination.join("two")).unwrap(), b"occupied");
    }

    #[test]
    fn dropped_files_use_the_target_folder_and_report_partial_completion() {
        let dir = TempDir::new("drop");
        let destination = dir.path().join("folder");
        fs::create_dir(&destination).unwrap();
        let src = dir.path().join("example");
        fs::write(&src, "original").unwrap();
        fs::write(destination.join("example"), "keep").unwrap();
        let (mut ctrl, init, _) = FilesController::new(
            dir.path().into(),
            SavedState::default(),
            dir.path().into(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());
        let job = ctrl
            .start_copy_paths(&[src.clone(), dir.path().join("missing")], destination.clone())
            .unwrap();
        assert!(
            ctrl.start_copy_paths(std::slice::from_ref(&src), destination.clone())
                .is_none()
        );
        let reload = ctrl.apply_mutation_result(job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.error.as_ref().unwrap().contains("Copied 1 of 2"));
        assert_eq!(fs::read(destination.join("example")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(destination).unwrap().count(), 2);
        assert_eq!(fs::read(src).unwrap(), b"original");
    }

    #[test]
    fn mutation_workflows_run_off_thread_and_preserve_prompts_when_busy() {
        let dir = TempDir::new("mutations");
        let sub = dir.path().join("dest");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("notes.txt");
        fs::write(&file, "hello").unwrap();
        let trash = dir.path().join(".Trash");

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.set_trash_root_override(trash.clone());
        ctrl.apply_initial_open(init.run());

        // Create a folder via prompt mutation.
        ctrl.begin_prompt(PromptMode::NewFolder(dir.path().to_path_buf()));
        let mk_job = match ctrl.submit_prompt("alpha".into()) {
            PromptSubmitAction::Mutation(job) => job,
            _ => panic!("expected NewFolder mutation job"),
        };
        assert_eq!(ctrl.active_operation, Some("Creating folder…"));
        ctrl.dismiss_notice();
        assert_eq!(ctrl.active_operation, Some("Creating folder…"));

        // Overlapping mutations surface a busy notice and keep prompt / confirm overlay intact.
        assert!(ctrl.start_duplicate().is_none());
        assert_eq!(ctrl.error.as_deref(), Some(BUSY_MUTATION_ERROR));

        ctrl.prompt = Some(PromptMode::Rename(file.clone()));
        assert!(matches!(
            ctrl.submit_prompt("renamed.txt".into()),
            PromptSubmitAction::None
        ));
        assert!(
            matches!(ctrl.prompt, Some(PromptMode::Rename(_))),
            "rename prompt must stay open instead of silently dropping while busy"
        );
        assert_eq!(ctrl.error.as_deref(), Some(BUSY_MUTATION_ERROR));
        ctrl.prompt = None;

        let target_entry = ctrl.pane().entries[0].clone();
        ctrl.show_confirm_delete(target_entry.clone());
        assert!(ctrl.start_delete_permanent(target_entry).is_none());
        assert!(
            matches!(ctrl.overlay, Some(Overlay::ConfirmDelete(_))),
            "delete confirmation must stay open while busy"
        );
        ctrl.dismiss_overlay();

        let reload = ctrl.apply_mutation_result(mk_job.run()).unwrap();
        assert!(ctrl.active_operation.is_none());
        assert_eq!(ctrl.status.as_deref(), Some("Created folder alpha"));
        drain_reload(&mut ctrl, reload);
        assert_eq!(ctrl.pane().selected_entry().unwrap().name, "alpha");

        // Select notes.txt, cut it, navigate into dest, and paste.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        assert!(ctrl.cut_selected());
        assert!(ctrl.clipboard.first().unwrap().identity.is_some());

        let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
        ctrl.apply_pane_load(nav.run());
        let paste_job = ctrl.start_paste(1).unwrap();
        let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.clipboard.is_empty(), "spent cut clears clipboard");
        assert!(sub.join("notes.txt").exists());
        assert!(!file.exists());

        // Trash round-trip through controller jobs.
        let moved_entry = ctrl.pane().selected_entry().unwrap().clone();
        let trash_job = ctrl.start_trash(moved_entry).unwrap();
        let reload = ctrl.apply_mutation_result(trash_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(!sub.join("notes.txt").exists());
        assert!(trash.join("files/notes.txt").exists());
    }

    #[test]
    fn miller_columns_and_image_probing_populate_caches_with_zero_render_io() {
        let dir = TempDir::new("caches");
        let child = dir.path().join("photos");
        fs::create_dir(&child).unwrap();
        let pic = child.join("sample.png");
        image::RgbaImage::new(16, 12).save(&pic).unwrap();
        let doc = child.join("notes.txt");
        fs::write(&doc, "line 1\nline 2").unwrap();

        let saved = SavedState {
            view_mode: ViewMode::Columns,
            show_inspector: true,
            ..Default::default()
        };

        let (mut ctrl, init, _sidebar) =
            FilesController::new(dir.path().to_path_buf(), saved, child.clone(), MockLauncher::ok());
        ctrl.apply_initial_open(init.run());

        // Columns cache populates ancestor directory asynchronously.
        assert!(ctrl.columns_cache.get(dir.path()).is_none());
        let col_job = ctrl.sync_columns_job().unwrap();
        assert!(ctrl.apply_columns_result(col_job.run()));
        let anc = ctrl.columns_cache.get(dir.path()).unwrap();
        assert_eq!(anc.len(), 1);
        assert_eq!(anc[0].name, "photos");

        // Switch to Grid and run async image probe; before probing, can_preview_image is false.
        ctrl.set_view_mode(ViewMode::Grid);
        let pic_idx = ctrl.pane().entries.iter().position(|e| e.name == "sample.png").unwrap();
        ctrl.pane_mut().selected = Some(pic_idx);
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[pic_idx]));

        let probe_job = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe_job.run()));
        assert!(ctrl.can_preview_image(&ctrl.pane().entries[pic_idx]));

        // Frame image tracking picks up sample.png and releases it when replaced on disk.
        assert!(ctrl.plan_image_release().is_empty());
        assert!(ctrl.grid_thumbnails[0].contains(&pic));

        // Replace sample.png with a different size and re-probe after invalidation.
        image::RgbaImage::new(32, 24).save(&pic).unwrap();
        let reload = ctrl.reload_all(None);
        drain_reload(&mut ctrl, reload);
        let reprobe = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(reprobe.run()));
        let released = ctrl.plan_image_release();
        assert!(
            released.contains(&pic),
            "changed image must be released so GPUI re-decodes"
        );

        // Quick preview loads text asynchronously, and dismissing invalidates late results.
        let txt_idx = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt").unwrap();
        ctrl.pane_mut().selected = Some(txt_idx);
        let qp_job = ctrl.toggle_quick_preview().unwrap();
        assert!(matches!(
            ctrl.overlay,
            Some(Overlay::QuickPreview(_, QuickPreviewContent::Loading))
        ));
        assert!(ctrl.apply_quick_preview_result(qp_job.run()));
        assert!(matches!(
            &ctrl.overlay,
            Some(Overlay::QuickPreview(_, QuickPreviewContent::Ready(Some(t)))) if t == "line 1\nline 2"
        ));

        // Closing quick preview rejects a late completion from an earlier open.
        ctrl.dismiss_overlay();
        let stale_qp = ctrl.toggle_quick_preview().unwrap();
        ctrl.dismiss_overlay();
        let fresh_qp = ctrl.toggle_quick_preview().unwrap();
        assert!(!ctrl.apply_quick_preview_result(stale_qp.run()));
        assert!(ctrl.apply_quick_preview_result(fresh_qp.run()));
    }

    #[test]
    fn selection_survives_a_refresh_and_extraction_respects_later_navigation() {
        let dir = TempDir::new("archive-pane");
        for name in ["a", "b", "c"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let (mut ctrl, init, _) = FilesController::new(
            dir.path().into(),
            SavedState::default(),
            dir.path().into(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());
        ctrl.pane_mut().extend_selection(1);
        ctrl.pane_mut().select(2, true, false);
        ctrl.pane_mut().select(1, true, false);
        let reload = ctrl.reload_all(None);
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.pane().is_selected(0) && ctrl.pane().is_selected(2));
        assert!(!ctrl.pane().is_selected(1));
        let archive = archive::run(
            archive::Action::Compress(archive::Format::Zip),
            &[dir.path().join("a")],
            &archive::Progress::default(),
        )
        .unwrap();
        let job = ctrl.start_archive(archive::Action::Extract, vec![archive]).unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let nav = ctrl.navigate_active(Location::Directory(elsewhere.clone()), None);
        ctrl.apply_pane_load(nav.run());
        let reload = ctrl.apply_mutation_result(job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert_eq!(ctrl.pane().location, Location::Directory(elsewhere));
        assert!(dir.path().join("a (copy)/a").exists());
    }

    #[test]
    fn failed_duplicate_reloads_both_panes_when_the_source_disappears() {
        let dir = TempDir::new("failed-duplicate");
        let source = dir.path().join("notes.txt");
        fs::write(&source, "notes").unwrap();
        let (mut ctrl, init, _) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());
        let split = ctrl.toggle_split().unwrap();
        ctrl.apply_pane_load(split.run());

        let duplicate = ctrl.start_duplicate().unwrap();
        fs::remove_file(source).unwrap();
        let reload = ctrl
            .apply_mutation_result(duplicate.run())
            .expect("refresh after failure");
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.error.is_some());
        assert!(ctrl.panes.iter().all(|pane| pane.entries.is_empty()));
    }

    #[test]
    fn stale_cut_paste_is_refused_and_path_prompt_resolves_off_thread() {
        let dir = TempDir::new("stale-cut");
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("doc.txt");
        fs::write(&file, "v1").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Cut doc.txt, then replace it on disk before pasting.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "doc.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        assert!(ctrl.cut_selected());
        fs::write(dir.path().join("doc.txt.new"), "v2").unwrap();
        fs::rename(dir.path().join("doc.txt.new"), &file).unwrap();

        // Navigate via Path prompt resolved off-thread into `sub`.
        ctrl.begin_prompt(PromptMode::Path);
        let resolve_job = match ctrl.submit_prompt("sub".into()) {
            PromptSubmitAction::ResolvePath(job) => job,
            _ => panic!("expected PathResolveJob"),
        };
        let pane_job = ctrl.apply_path_resolve(resolve_job.run()).unwrap();
        assert!(ctrl.apply_pane_load(pane_job.run()));
        assert_eq!(ctrl.pane().location, Location::Directory(sub.clone()));

        // Paste refuses because inode changed after cut, clears clipboard, and does not move the new file.
        let paste_job = ctrl.start_paste(1).unwrap();
        let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.clipboard.is_empty());
        assert!(ctrl.error.as_deref().unwrap().contains("not what was cut"));
        assert!(file.exists());
        assert!(!sub.join("doc.txt").exists());
    }

    #[test]
    fn cut_uses_listed_identity_and_refuses_replacement_made_after_listing() {
        let dir = TempDir::new("cut-listed-id");
        let sub = dir.path().join("dest");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("draft.txt");
        fs::write(&file, "v1").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // External process replaces draft.txt with a new inode after the folder was listed.
        fs::write(dir.path().join("draft.txt.tmp"), "v2").unwrap();
        fs::rename(dir.path().join("draft.txt.tmp"), &file).unwrap();

        // Cutting uses the listed inode (zero UI-thread stat, zero post-Ctrl+X race that could
        // adopt a replacement file), so pasting refuses to move the unexpected replacement.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "draft.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        assert!(ctrl.cut_selected());

        let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
        ctrl.apply_pane_load(nav.run());
        let paste_job = ctrl.start_paste(1).unwrap();
        let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.clipboard.is_empty());
        assert!(ctrl.error.as_deref().unwrap().contains("not what was cut"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "v2");
        assert!(!sub.join("draft.txt").exists());
    }

    #[test]
    fn context_menu_actions_target_captured_entry_across_in_flight_reload() {
        let dir = TempDir::new("ctx-target");
        let file_a = dir.path().join("a.txt");
        let file_b = dir.path().join("b.txt");
        fs::write(&file_a, "a").unwrap();
        fs::write(&file_b, "b").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        let idx_a = ctrl.pane().entries.iter().position(|e| e.name == "a.txt").unwrap();
        let idx_b = ctrl.pane().entries.iter().position(|e| e.name == "b.txt").unwrap();
        let entry_b = ctrl.pane().entries[idx_b].clone();
        ctrl.pane_mut().selected = Some(idx_a);

        // Start a slow refresh with A selected, then right-click B before the refresh completes.
        let reload = ctrl.reload_all(None);
        ctrl.open_context_menu_for(0, idx_b, entry_b.clone());
        drain_reload(&mut ctrl, reload);

        // Reload must preserve B as selected rather than snapping back to A.
        assert_eq!(ctrl.pane().selected_entry().map(|e| e.name.as_str()), Some("b.txt"));

        // Even if selection moves back to A while ContextMenu(B) is open, Space previews B.
        ctrl.pane_mut().selected = Some(idx_a);
        let qp_job = ctrl.toggle_quick_preview().unwrap();
        assert_eq!(qp_job.entry.path, file_b);
        ctrl.dismiss_overlay();

        // Invoking context-menu actions on captured B acts on B even when A is selected.
        ctrl.copy_entry(entry_b.clone());
        assert_eq!(ctrl.clipboard.first().map(|c| c.path.as_path()), Some(file_b.as_path()));
        assert!(ctrl.cut_entry(entry_b.clone()));
        assert_eq!(ctrl.clipboard.first().map(|c| c.path.as_path()), Some(file_b.as_path()));

        let dup_job = ctrl.start_duplicate_entry(entry_b.clone()).unwrap();
        let after = ctrl.apply_mutation_result(dup_job.run()).unwrap();
        drain_reload(&mut ctrl, after);
        assert!(dir.path().join("b (copy).txt").exists());
        assert!(!dir.path().join("a (copy).txt").exists());
    }

    #[test]
    fn quit_is_deferred_while_mutation_or_preference_save_is_in_flight() {
        let dir = TempDir::new("quit-guard");
        fs::write(dir.path().join("one.txt"), "1").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Idle: quit is allowed immediately.
        assert!(ctrl.request_quit(false));
        assert!(!ctrl.quit_requested);

        // Preference save in flight: quit is deferred until save clears.
        assert!(!ctrl.request_quit(true));
        assert!(ctrl.quit_requested);
        assert!(!ctrl.should_finish_quit(true));
        assert!(ctrl.should_finish_quit(false));
        ctrl.quit_requested = false;

        // Mutation in flight: quit is deferred, new mutations are refused, and finishing completes quit.
        let dup = ctrl.start_duplicate().unwrap();
        assert!(!ctrl.request_quit(false));
        assert!(ctrl.quit_requested);
        assert!(!ctrl.should_finish_quit(false));
        assert!(
            ctrl.start_duplicate().is_none(),
            "no new mutation once quit is requested"
        );

        // Completing the mutation while quit_requested skips reload and lets quit proceed.
        assert!(ctrl.apply_mutation_result(dup.run()).is_none());
        assert!(ctrl.should_finish_quit(false));
        assert!(!ctrl.should_finish_quit(true));
    }

    #[test]
    fn returning_to_grid_does_not_decode_replaced_animated_webp_before_reprobe() {
        let dir = TempDir::new("webp-reprobe");
        let pic = dir.path().join("banner.webp");

        let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
            let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
            buf.push(if animated { 0x02 } else { 0x00 });
            buf.extend_from_slice(&[0, 0, 0]);
            let wm1 = (w - 1).to_le_bytes();
            let hm1 = (h - 1).to_le_bytes();
            buf.extend_from_slice(&wm1[..3]);
            buf.extend_from_slice(&hm1[..3]);
            buf
        };

        // Initially a small still WebP in Grid view.
        fs::write(&pic, make_vp8x(false, 64, 64)).unwrap();
        let saved = SavedState {
            view_mode: ViewMode::Grid,
            show_inspector: false,
            ..Default::default()
        };
        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            saved,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        let probe1 = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe1.run()));
        assert!(ctrl.plan_image_release().is_empty());
        assert!(ctrl.grid_thumbnails[0].contains(&pic));

        // Leave Grid: GPUI drops the decoded asset and verified drops the path.
        ctrl.set_view_mode(ViewMode::List);
        assert!(ctrl.sync_image_probe_job().is_none());
        let released = ctrl.plan_image_release();
        assert!(released.contains(&pic));

        // While off-screen, the still WebP is replaced with an animated WebP.
        fs::write(&pic, make_vp8x(true, 64, 64)).unwrap();

        // Return to Grid: schedule the re-probe, but render a frame BEFORE the probe completes.
        ctrl.set_view_mode(ViewMode::Grid);
        let reprobe = ctrl.sync_image_probe_job().unwrap();
        let _ = ctrl.plan_image_release();
        assert!(
            !ctrl.grid_thumbnails[0].contains(&pic),
            "unverified off-screen image must not authorize a fresh decode before revalidation"
        );
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[0]));

        // After the re-probe completes, animated WebP stays rejected.
        assert!(ctrl.apply_image_probe_result(reprobe.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.grid_thumbnails[0].contains(&pic));
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[0]));
    }

    #[test]
    fn older_path_resolve_cannot_close_newer_prompt() {
        let dir = TempDir::new("path-race");
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("keep.txt");
        fs::write(&file, "x").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        ctrl.begin_prompt(PromptMode::Path);
        let resolve_job = match ctrl.submit_prompt("sub".into()) {
            PromptSubmitAction::ResolvePath(job) => job,
            _ => panic!("expected PathResolveJob"),
        };

        // User opens Rename before the earlier PathResolveJob completes.
        ctrl.begin_prompt(PromptMode::Rename(file.clone()));
        assert!(ctrl.apply_path_resolve(resolve_job.run()).is_none());
        assert_eq!(ctrl.prompt, Some(PromptMode::Rename(file)));
        assert_eq!(ctrl.pane().location, Location::Directory(dir.path().to_path_buf()));
    }

    #[test]
    fn mutation_prefer_select_only_applies_to_originating_pane_and_directory() {
        let dir = TempDir::new("mut-pane-target");
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        fs::create_dir(&dir_a).unwrap();
        fs::create_dir(&dir_b).unwrap();
        fs::write(dir_b.join("first.txt"), "1").unwrap();
        fs::write(dir_b.join("second.txt"), "2").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir_a.clone(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Open a second pane on dir_b and select second.txt.
        let split_job = ctrl.toggle_split().unwrap();
        ctrl.apply_pane_load(split_job.run());
        let nav_b = ctrl.navigate_active(Location::Directory(dir_b.clone()), None);
        ctrl.apply_pane_load(nav_b.run());
        let second_idx = ctrl.pane().entries.iter().position(|e| e.name == "second.txt").unwrap();
        ctrl.pane_mut().selected = Some(second_idx);

        // Switch back to pane 0 (dir_a) and start creating a new folder, then switch to pane 1
        // before the mutation finishes.
        ctrl.activate_pane(0);
        ctrl.begin_prompt(PromptMode::NewFolder(dir_a.clone()));
        let mk_job = match ctrl.submit_prompt("created".into()) {
            PromptSubmitAction::Mutation(job) => job,
            _ => panic!("expected NewFolder mutation"),
        };
        ctrl.activate_pane(1);

        let reload = ctrl.apply_mutation_result(mk_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);

        // Pane 1 must retain its selection of second.txt (not reset to first.txt), while pane 0
        // selects the newly created folder.
        assert_eq!(
            ctrl.panes[1].selected_entry().map(|e| e.name.as_str()),
            Some("second.txt")
        );
        assert_eq!(ctrl.panes[0].selected_entry().map(|e| e.name.as_str()), Some("created"));
    }

    #[test]
    fn over_budget_grid_image_replaced_with_animated_webp_revalidates_before_quick_preview() {
        let dir = TempDir::new("over-budget-webp");
        let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
            let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
            buf.push(if animated { 0x02 } else { 0x00 });
            buf.extend_from_slice(&[0, 0, 0]);
            let wm1 = (w - 1).to_le_bytes();
            let hm1 = (h - 1).to_le_bytes();
            buf.extend_from_slice(&wm1[..3]);
            buf.extend_from_slice(&hm1[..3]);
            buf
        };

        // Two 6000x6000 images (36 MP each, <= 40 MP preview limit) fill the 64 MP Grid budget:
        // the first fits (36 MP), leaving 28 MP; the second (36 MP) exceeds the remaining budget,
        // so it is probed in Grid but never decoded into `images_on_screen`.
        let first = dir.path().join("01_first.webp");
        let second = dir.path().join("02_second.webp");
        fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
        fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

        let saved = SavedState {
            view_mode: ViewMode::Grid,
            show_inspector: false,
            ..Default::default()
        };
        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            saved,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Probe both images in Grid and render a frame: only `first` is decoded on screen.
        let probe = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe.run()));
        assert!(ctrl.plan_image_release().is_empty());
        assert!(ctrl.grid_thumbnails[0].contains(&first));
        assert!(!ctrl.grid_thumbnails[0].contains(&second));

        // While staying in Grid, replace the off-budget `second` with an animated WebP.
        fs::write(&second, make_vp8x(true, 64, 64)).unwrap();

        // Opening Quick Preview on `second` must unverify it and refuse decoding before re-probe.
        let second_idx = ctrl.pane().entries.iter().position(|e| e.path == second).unwrap();
        ctrl.pane_mut().selected = Some(second_idx);
        assert!(ctrl.toggle_quick_preview().is_none());
        let reprobe = ctrl
            .sync_image_probe_job()
            .expect("off-budget image must be re-probed before Quick Preview decodes it");
        let _ = ctrl.plan_image_release();
        assert!(
            !ctrl.can_preview_image(&ctrl.pane().entries[second_idx]),
            "must not authorize fresh decode of unverified replacement before re-probe completes"
        );

        // Once re-probe finishes, the animated WebP stays rejected.
        assert!(ctrl.apply_image_probe_result(reprobe.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));
    }

    #[test]
    fn refresh_before_initial_open_finishes_does_not_break_file_argument_startup() {
        let dir = TempDir::new("startup-file-arg");
        let file = dir.path().join("target.txt");
        fs::write(&file, "hello").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            file.clone(),
            MockLauncher::ok(),
        );

        // Press F5 before the initial startup job resolves the file argument.
        let reload = ctrl.reload_all(None);
        assert!(
            reload.pane_jobs.is_empty(),
            "refresh must not supersede startup's InitialOpenJob with a raw directory read"
        );
        drain_reload(&mut ctrl, reload);

        // Startup still finishes, opens the parent folder, and selects target.txt.
        let (changed, follow_up) = ctrl.apply_initial_open(init.run());
        assert!(changed);
        assert!(follow_up.is_none());
        assert_eq!(ctrl.pane().location, Location::Directory(dir.path().to_path_buf()));
        assert_eq!(
            ctrl.pane().selected_entry().map(|e| e.path.as_path()),
            Some(file.as_path())
        );
        assert_eq!(ctrl.pane().error, None);

        // If hidden-file visibility or sort changes during startup, apply_initial_open returns a
        // follow-up reload using the updated options instead of leaving stale entries on screen,
        // and preserves any selection change the person makes while that follow-up reload runs.
        let other = dir.path().join("other.txt");
        let hidden = dir.path().join(".secret.txt");
        fs::write(&other, "other").unwrap();
        fs::write(&hidden, "shh").unwrap();
        let (mut ctrl2, init2, _sidebar2) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            file.clone(),
            MockLauncher::ok(),
        );
        let (_saved, toggle_batch) = ctrl2.toggle_hidden();
        assert!(toggle_batch.pane_jobs.is_empty());
        let (changed2, follow_up2) = ctrl2.apply_initial_open(init2.run());
        assert!(changed2);
        let reload_job = follow_up2.expect("toggling hidden during startup must queue follow-up reload");
        // User selects `other.txt` before the follow-up reload finishes.
        let other_idx = ctrl2.pane().entries.iter().position(|e| e.path == other).unwrap();
        ctrl2.pane_mut().selected = Some(other_idx);
        assert!(ctrl2.apply_pane_load(reload_job.run()));
        assert!(
            ctrl2.pane().entries.iter().any(|e| e.name == ".secret.txt"),
            "follow-up reload must show hidden files enabled during startup"
        );
        assert_eq!(
            ctrl2.pane().selected_entry().map(|e| e.path.as_path()),
            Some(other.as_path()),
            "follow-up startup reload must preserve user selection changes made while reloading"
        );
    }

    #[test]
    fn mutation_in_search_results_keeps_selection_on_renamed_item() {
        let dir = TempDir::new("search-rename");
        let nested = dir.path().join("sub");
        fs::create_dir(&nested).unwrap();
        let file = nested.join("report-old.txt");
        fs::write(&file, "data").unwrap();
        fs::write(nested.join("report-aaa.txt"), "other").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Search for "report" and rename report-old.txt -> report-new.txt.
        let search_job = ctrl.navigate_active(
            Location::Search {
                root: dir.path().to_path_buf(),
                query: "report".into(),
            },
            None,
        );
        assert!(ctrl.apply_pane_load(search_job.run()));
        ctrl.begin_prompt(PromptMode::Rename(file));
        let rename_job = match ctrl.submit_prompt("report-new.txt".into()) {
            PromptSubmitAction::Mutation(job) => job,
            _ => panic!("expected Rename mutation"),
        };
        let reload = ctrl.apply_mutation_result(rename_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);

        assert_eq!(
            ctrl.pane().selected_entry().map(|e| e.name.as_str()),
            Some("report-new.txt")
        );
    }

    #[test]
    fn permanent_delete_refuses_replacement_item_with_different_identity() {
        let dir = TempDir::new("perm-delete-id");
        let target = dir.path().join("important.txt");
        fs::write(&target, "original").unwrap();

        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());
        let listed_entry = ctrl.pane().selected_entry().unwrap().clone();

        // Confirm permanent delete, then replace the file on disk before the worker runs.
        ctrl.show_confirm_delete(listed_entry.clone());
        let del_job = ctrl.start_delete_permanent(listed_entry).unwrap();
        fs::write(dir.path().join("important.txt.tmp"), "replacement").unwrap();
        fs::rename(dir.path().join("important.txt.tmp"), &target).unwrap();

        let reload = ctrl.apply_mutation_result(del_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(
            ctrl.error.as_deref().unwrap().contains("nothing was deleted"),
            "permanent delete must refuse an item replaced since listing"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "replacement");
    }

    #[test]
    fn inspector_revalidates_over_budget_grid_image_on_context_menu_and_pane_switch() {
        let dir = TempDir::new("over-budget-inspector");
        let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
            let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
            buf.push(if animated { 0x02 } else { 0x00 });
            buf.extend_from_slice(&[0, 0, 0]);
            let wm1 = (w - 1).to_le_bytes();
            let hm1 = (h - 1).to_le_bytes();
            buf.extend_from_slice(&wm1[..3]);
            buf.extend_from_slice(&hm1[..3]);
            buf
        };

        let first = dir.path().join("01_first.webp");
        let second = dir.path().join("02_second.webp");
        fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
        fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

        let saved = SavedState {
            view_mode: ViewMode::Grid,
            show_inspector: true,
            ..Default::default()
        };
        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            saved,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Probe both tiles; only `first` fits the thumbnail budget and is decoded on screen.
        let probe = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe.run()));
        let _ = ctrl.plan_image_release();
        assert!(ctrl.grid_thumbnails[0].contains(&first));
        assert!(!ctrl.grid_thumbnails[0].contains(&second));

        // Replace off-budget `second` with an animated WebP, then right-click it with Inspector open.
        fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
        let second_idx = ctrl.pane().entries.iter().position(|e| e.path == second).unwrap();
        let second_entry = ctrl.pane().entries[second_idx].clone();
        ctrl.open_context_menu_for(0, second_idx, second_entry);
        let reprobe = ctrl
            .sync_image_probe_job()
            .expect("right-clicking over-budget Grid tile must trigger re-probe for Inspector");
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));
        assert!(ctrl.apply_image_probe_result(reprobe.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));

        // Reset `second` back to a still WebP, open a split pane with pane 1 selecting `second`,
        // then switch active pane from 0 to 1 after replacing `second` with an animated WebP.
        fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();
        let reload = ctrl.reload_all(None);
        drain_reload(&mut ctrl, reload);
        let split_job = ctrl.toggle_split().unwrap();
        ctrl.apply_pane_load(split_job.run());
        ctrl.panes[0].selected = Some(0);
        ctrl.panes[1].selected = Some(second_idx);
        ctrl.activate_pane(0);
        let probe2 = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe2.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.grid_thumbnails[1].contains(&second));

        fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
        ctrl.activate_pane(1);
        let reprobe2 = ctrl
            .sync_image_probe_job()
            .expect("switching to split pane with off-budget Grid image selected must trigger re-probe");
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.can_preview_image(&ctrl.panes[1].entries[second_idx]));
        assert!(ctrl.apply_image_probe_result(reprobe2.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.can_preview_image(&ctrl.panes[1].entries[second_idx]));
    }

    #[test]
    fn split_pane_search_revalidates_over_budget_grid_image_before_decoding_thumbnail() {
        let dir = TempDir::new("split-budget-reprobe");
        let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
            let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
            buf.push(if animated { 0x02 } else { 0x00 });
            buf.extend_from_slice(&[0, 0, 0]);
            let wm1 = (w - 1).to_le_bytes();
            let hm1 = (h - 1).to_le_bytes();
            buf.extend_from_slice(&wm1[..3]);
            buf.extend_from_slice(&hm1[..3]);
            buf
        };

        let first = dir.path().join("01_first.webp");
        let second = dir.path().join("02_second.webp");
        fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
        fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

        let saved = SavedState {
            view_mode: ViewMode::Grid,
            show_inspector: false,
            ..Default::default()
        };
        let (mut ctrl, init, _sidebar) = FilesController::new(
            dir.path().to_path_buf(),
            saved,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Pane 0 probes both images in Grid; only `first` fits the 64 MP budget.
        let probe = ctrl.sync_image_probe_job().unwrap();
        assert!(ctrl.apply_image_probe_result(probe.run()));
        let _ = ctrl.plan_image_release();
        assert!(ctrl.grid_thumbnails[0].contains(&first));
        assert!(!ctrl.grid_thumbnails[0].contains(&second));

        // Replace off-budget `second` with an animated WebP, then open a split pane searching
        // solely for `second` while pane 0 keeps `second` in `wanted`.
        fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
        let split_job = ctrl.toggle_split().unwrap();
        ctrl.apply_pane_load(split_job.run());
        let search_job = ctrl.navigate_active(
            Location::Search {
                root: dir.path().to_path_buf(),
                query: "second".into(),
            },
            None,
        );
        assert!(ctrl.apply_pane_load(search_job.run()));

        // Before the re-probe completes, pane 1 must NOT admit `second` into its thumbnail budget.
        let reprobe = ctrl
            .sync_image_probe_job()
            .expect("off-screen image newly loaded in pane 1 must be re-probed");
        let _ = ctrl.plan_image_release();
        assert!(
            !ctrl.grid_thumbnails[1].contains(&second),
            "stale verification from pane 0 must not authorize a fresh Grid decode in pane 1"
        );

        // Once re-probe finishes, animated WebP remains rejected in both panes.
        assert!(ctrl.apply_image_probe_result(reprobe.run()));
        let _ = ctrl.plan_image_release();
        assert!(!ctrl.grid_thumbnails[1].contains(&second));
    }

    #[test]
    fn blocked_or_oversized_pin_state_surfaces_error_and_unpin_clears_stale_error() {
        let dir = TempDir::new("pin-errors");

        // Blocked startup state shows a startup error and refuses pin mutations immediately.
        let blocked_state = SavedState {
            persist_blocked: true,
            ..Default::default()
        };
        let (mut blocked_ctrl, _, _) = FilesController::new(
            dir.path().to_path_buf(),
            blocked_state,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        assert!(blocked_ctrl.error.is_some());
        assert!(
            blocked_ctrl
                .toggle_pin_current(Some(dir.path().to_path_buf()))
                .is_none()
        );
        assert!(blocked_ctrl.saved.pinned.is_empty());
        assert!(blocked_ctrl.status.is_none());

        // Pinning past the 256 KiB limit sets error; unpinning an existing pin clears it.
        let mut full_state = SavedState::default();
        for i in 0..3 {
            full_state
                .pinned
                .push(PathBuf::from(format!("/home/crowbar/projects/pinned-folder-{i:05}")));
        }
        let first_pin = full_state.pinned[0].clone();
        let (mut ctrl, _, _) = FilesController::new(
            dir.path().to_path_buf(),
            full_state,
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        assert!(ctrl.error.is_none());
        let huge = PathBuf::from(format!("/home/crowbar/{}", "a".repeat(256 * 1024)));
        assert!(ctrl.toggle_pin_current(Some(huge)).is_none());
        assert!(ctrl.error.is_some());
        assert!(ctrl.status.is_none());

        assert!(ctrl.toggle_pin_current(Some(first_pin)).is_some());
        assert!(
            ctrl.error.is_none(),
            "successful unpin must clear prior pin-limit error"
        );
        assert!(ctrl.status.as_deref().is_some_and(|s| s.starts_with("Unpinned")));
    }
}
