// SPDX-License-Identifier: MIT
//! Pure-Rust application state coordinator and background job definitions for Files.
//!
//! All disk I/O, directory scanning, image-header probing, text preview loading, filesystem
//! mutations, and external process launches are modeled as typed `*Job` values executed off the UI
//! thread and applied back with generation checks. `Render::render()` only reads cached snapshots.

use crate::{
    cache::{ColumnsCache, ColumnsRequest, ImageProbeCache, ImageProbeRequest, TextPreviewCache, TextPreviewRequest},
    fs_model::{self, Entry, ImageProbeOutcome, SidebarEntry, SortField, SortOrder},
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
    sidebar_gen: u64,
    initial_dir: PathBuf,
    home: PathBuf,
    listing: ListingOptions,
}

pub struct InitialOpenResult {
    pane_id: u64,
    generation: u64,
    sidebar_gen: u64,
    start_dir: PathBuf,
    select_file: Option<PathBuf>,
    entries: Result<Vec<Entry>, String>,
    home_dirs: Vec<SidebarEntry>,
    drives: Vec<SidebarEntry>,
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
        let home_dirs = fs_model::home_folders(&self.home);
        let drives = fs_model::drives();
        InitialOpenResult {
            pane_id: self.pane_id,
            generation: self.generation,
            sidebar_gen: self.sidebar_gen,
            start_dir,
            select_file,
            entries,
            home_dirs,
            drives,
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

pub struct CutIdentityJob {
    pub generation: u64,
    path: PathBuf,
}

pub struct CutIdentityResult {
    pub generation: u64,
    path: PathBuf,
    identity: Option<(u64, u64)>,
}

impl CutIdentityJob {
    pub fn run(self) -> CutIdentityResult {
        let identity = fs_model::item_identity(&self.path);
        CutIdentityResult {
            generation: self.generation,
            path: self.path,
            identity,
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
    generation: u64,
    entry: Entry,
    show_hidden: bool,
}

pub struct QuickPreviewResult {
    generation: u64,
    path: PathBuf,
    text: Option<String>,
}

impl QuickPreviewJob {
    pub fn run(self) -> QuickPreviewResult {
        let text = if self.entry.is_dir {
            fs_model::read_directory(&self.entry.path, self.show_hidden, SortField::Name, SortOrder::Asc)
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
    Paste { clip: FileClipboard, dst_dir: PathBuf },
    Duplicate { src: PathBuf },
    Rename { src: PathBuf, new_name: String },
    NewFolder { dir: PathBuf, name: String },
    Trash { entry: Entry, trash_root: Option<PathBuf> },
    Restore { entry: Entry, trash_root: Option<PathBuf> },
    DeletePermanent { entry: Entry },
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
    clear_clipboard_if_matches: Option<FileClipboard>,
    pub should_reload: bool,
}

impl MutationResult {
    fn ok(pane_id: u64, status: String, prefer_select: Option<PathBuf>) -> Self {
        Self {
            pane_id,
            status: Some(status),
            error: None,
            prefer_select,
            clear_clipboard_if_matches: None,
            should_reload: true,
        }
    }

    fn err(pane_id: u64, error: String, should_reload: bool) -> Self {
        Self {
            pane_id,
            status: None,
            error: Some(error),
            prefer_select: None,
            clear_clipboard_if_matches: None,
            should_reload,
        }
    }

    fn with_clear_clipboard(mut self, clip: Option<FileClipboard>) -> Self {
        self.clear_clipboard_if_matches = clip;
        self
    }
}

impl MutationJob {
    pub fn run(self) -> MutationResult {
        let pane_id = self.pane_id;
        match self.kind {
            MutationKind::Paste { clip, dst_dir } => {
                if !clip.may_paste(fs_model::item_identity(&clip.path)) {
                    let msg = format!(
                        "“{}” is not what was cut any more; nothing was moved.",
                        clip.path.display()
                    );
                    return MutationResult::err(pane_id, msg, false).with_clear_clipboard(Some(clip));
                }
                let (result, cut_spent) = match clip.op {
                    ClipboardOp::Copy => (fs_model::copy_entry(&clip.path, &dst_dir), false),
                    ClipboardOp::Cut => match fs_model::move_entry(&clip.path, &dst_dir) {
                        Ok(dest) => (Ok(dest), true),
                        // A move that published a copy but kept its original is spent all the same:
                        // pasted again, it would make a second copy. One that moved nothing can be
                        // tried again.
                        Err(failure) => (Err(failure.message), failure.copied),
                    },
                };
                let clear_clip = cut_spent.then_some(clip.clone());
                match result {
                    Ok(dest) => {
                        let status = format!(
                            "{} {}",
                            if clip.op == ClipboardOp::Copy {
                                "Copied"
                            } else {
                                "Moved"
                            },
                            dest.file_name().and_then(|n| n.to_str()).unwrap_or("")
                        );
                        MutationResult::ok(pane_id, status, Some(dest)).with_clear_clipboard(clear_clip)
                    }
                    // A failed paste can still have changed the disk; show what is there now.
                    Err(e) => MutationResult::err(pane_id, e, true).with_clear_clipboard(clear_clip),
                }
            }
            MutationKind::Duplicate { src } => match fs_model::duplicate_entry(&src) {
                Ok(dup) => MutationResult::ok(
                    pane_id,
                    format!(
                        "Duplicated as “{}”",
                        dup.file_name().and_then(|n| n.to_str()).unwrap_or("")
                    ),
                    Some(dup),
                ),
                Err(e) => MutationResult::err(pane_id, e, false),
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
                Err(e) => MutationResult::err(pane_id, e, false),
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
                Err(e) => MutationResult::err(pane_id, e, false),
            },
            MutationKind::Trash { entry, trash_root } => {
                let res = match trash_root {
                    Some(root) => fs_model::move_to_trash_in(&entry.path, &root),
                    None => fs_model::move_to_trash(&entry.path),
                };
                match res {
                    Ok(_) => MutationResult::ok(pane_id, format!("Moved “{}” to Trash", entry.name), None),
                    // A failed trash can still have changed the disk; show what is there now.
                    Err(e) => MutationResult::err(pane_id, e, true),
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
                    // A failed restore can still have changed the disk; show what is there now.
                    Err(e) => MutationResult::err(pane_id, e, true),
                }
            }
            MutationKind::DeletePermanent { entry } => match fs_model::delete_permanently(&entry.path) {
                Ok(()) => MutationResult::ok(pane_id, format!("Deleted “{}” permanently", entry.name), None),
                // A delete that stopped partway has still removed some of it; show what is left.
                Err(e) => MutationResult::err(pane_id, e, true),
            },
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
    pub clipboard: Option<FileClipboard>,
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
    cut_identity_gen: u64,
    cut_identity_pending: Option<u64>,
    pub mutation_in_flight: bool,
    pub quit_requested: bool,
    launcher: Arc<dyn ExternalLauncher>,
    trash_root_override: Option<PathBuf>,
}

impl FilesController {
    /// Construct the controller and return the initial background load job without doing any
    /// synchronous directory listing on the calling thread.
    pub fn new(
        home: PathBuf,
        saved: SavedState,
        initial_dir: PathBuf,
        launcher: Arc<dyn ExternalLauncher>,
    ) -> (Self, InitialOpenJob) {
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

        let job = InitialOpenJob {
            pane_id: primary.id,
            generation,
            sidebar_gen,
            initial_dir,
            home: home.clone(),
            listing,
        };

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
            clipboard: None,
            prompt: None,
            prompt_pane: 0,
            overlay: None,
            status: None,
            error: None,
            columns_cache: ColumnsCache::default(),
            image_probe: ImageProbeCache::default(),
            inspector_preview: TextPreviewCache::default(),
            grid_thumbnails: Vec::new(),
            images_on_screen: HashSet::new(),
            quick_preview_gen: 0,
            sidebar_gen,
            path_resolve_gen: 0,
            cut_identity_gen: 0,
            cut_identity_pending: None,
            mutation_in_flight: false,
            quit_requested: false,
            launcher,
            trash_root_override: None,
        };
        (controller, job)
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
        self.clipboard = None;
        self.cut_identity_pending = None;
        self.clear_notices();
    }

    pub fn select_entry(&mut self, pane_idx: usize, row_idx: usize) {
        self.active_pane = pane_idx;
        self.dismiss_overlay();
        self.panes[pane_idx].selected = Some(row_idx);
    }

    pub fn open_context_menu_for(&mut self, pane_idx: usize, row_idx: usize, entry: Entry) {
        self.active_pane = pane_idx;
        self.panes[pane_idx].selected = Some(row_idx);
        self.show_context_menu(entry);
    }

    pub fn activate_pane(&mut self, pane_idx: usize) {
        self.active_pane = pane_idx;
    }

    pub fn apply_initial_open(&mut self, result: InitialOpenResult) -> bool {
        let mut changed = false;
        if result.sidebar_gen == self.sidebar_gen {
            self.home_dirs = result.home_dirs;
            self.drives = result.drives;
            changed = true;
        }
        if let Some(pane) = self.panes.iter_mut().find(|p| p.id == result.pane_id)
            && pane.load_generation == result.generation
        {
            pane.location = Location::Directory(result.start_dir);
            if pane.apply_load(result.generation, result.entries) {
                if let Some(file) = result.select_file
                    && let Some(idx) = pane.entries.iter().position(|e| e.path == file)
                {
                    pane.selected = Some(idx);
                }
                changed = true;
            }
        }
        changed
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
        for pane in &mut self.panes {
            let pick = target.as_ref().and_then(|(pane_id, path)| {
                let matches_pane = pane.id == *pane_id;
                let matches_dir =
                    matches!(&pane.location, Location::Directory(dir) if Some(dir.as_path()) == path.parent());
                (matches_pane && matches_dir).then(|| path.clone())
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
        let Some(pane) = self.panes.iter_mut().find(|p| p.id == result.pane_id) else {
            return false;
        };
        pane.apply_load(result.generation, result.entries)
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
        let pinned = self.saved.toggle_pin(&dir);
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("folder");
        self.status = Some(if pinned {
            format!("Pinned “{name}”")
        } else {
            format!("Unpinned “{name}”")
        });
        Some(self.saved.clone())
    }

    pub fn copy_entry(&mut self, entry: Entry) {
        self.cut_identity_gen = self.cut_identity_gen.wrapping_add(1);
        self.cut_identity_pending = None;
        self.clipboard = Some(FileClipboard {
            op: ClipboardOp::Copy,
            identity: entry.identity,
            path: entry.path,
        });
        self.status = Some(format!("Copied “{}”", entry.name));
    }

    pub fn copy_selected(&mut self) -> bool {
        let Some(entry) = self.pane().selected_entry().cloned() else {
            return false;
        };
        self.copy_entry(entry);
        true
    }

    /// Put `entry` on the clipboard as a Cut and return a background job that records the item's
    /// live device/inode at cut time (so an external atomic save before `Ctrl+X` is accepted, while
    /// a replacement after `Ctrl+X` is still refused).
    pub fn cut_entry(&mut self, entry: Entry) -> Option<CutIdentityJob> {
        if self.pane().location.is_trash() {
            return None;
        }
        self.cut_identity_gen = self.cut_identity_gen.wrapping_add(1);
        let generation = self.cut_identity_gen;
        self.cut_identity_pending = Some(generation);
        let path = entry.path.clone();
        self.clipboard = Some(FileClipboard {
            op: ClipboardOp::Cut,
            identity: entry.identity,
            path: entry.path,
        });
        self.status = Some(format!("Cut “{}”", entry.name));
        Some(CutIdentityJob { generation, path })
    }

    pub fn cut_selected(&mut self) -> Option<CutIdentityJob> {
        let entry = self.pane().selected_entry().cloned()?;
        self.cut_entry(entry)
    }

    pub fn apply_cut_identity(&mut self, result: CutIdentityResult) -> bool {
        if result.generation != self.cut_identity_gen {
            return false;
        }
        if self.cut_identity_pending == Some(result.generation) {
            self.cut_identity_pending = None;
        }
        if let Some(clip) = &mut self.clipboard
            && clip.op == ClipboardOp::Cut
            && clip.path == result.path
        {
            clip.identity = result.identity;
            return true;
        }
        false
    }

    pub fn recover_cut_identity_panic(&mut self, generation: u64) {
        if self.cut_identity_pending == Some(generation) {
            self.cut_identity_pending = None;
        }
    }

    /// Ask whether the app may quit now. Returns `true` if no file mutation or preference save is
    /// in flight; otherwise records a deferred quit so closing completes as soon as the active
    /// writes finish.
    pub fn request_quit(&mut self, save_pending: bool) -> bool {
        if !self.mutation_in_flight && !save_pending {
            return true;
        }
        self.quit_requested = true;
        if self.mutation_in_flight {
            self.status = Some("Finishing current file operation before closing…".into());
        }
        false
    }

    pub fn should_finish_quit(&self, save_pending: bool) -> bool {
        self.quit_requested && !self.mutation_in_flight && !save_pending
    }

    pub fn recover_mutation_panic(&mut self) {
        self.mutation_in_flight = false;
        self.status = None;
        self.error = Some("The file operation failed unexpectedly.".into());
    }

    fn begin_mutation(&mut self, pending_status: &str, kind: MutationKind) -> Option<MutationJob> {
        if self.quit_requested {
            self.error = Some("Closing after the current file operation finishes.".into());
            return None;
        }
        if self.mutation_in_flight {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        self.clear_notices();
        self.mutation_in_flight = true;
        self.status = Some(pending_status.into());
        Some(MutationJob {
            pane_id: self.pane().id,
            kind,
            home: self.home.clone(),
        })
    }

    pub fn start_paste(&mut self) -> Option<MutationJob> {
        let clip = self.clipboard.clone()?;
        if self.mutation_in_flight {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        if clip.op == ClipboardOp::Cut && self.cut_identity_pending.is_some() {
            self.status = Some("Preparing cut item… try paste again.".into());
            return None;
        }
        let Some(dst_dir) = self.pane().location.directory().map(Path::to_path_buf) else {
            self.error = Some("Switch to a folder to paste here.".into());
            return None;
        };
        let verb = if clip.op == ClipboardOp::Copy {
            "Copying…"
        } else {
            "Moving…"
        };
        self.begin_mutation(verb, MutationKind::Paste { clip, dst_dir })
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
        if self.mutation_in_flight {
            self.error = Some(BUSY_MUTATION_ERROR.into());
            return None;
        }
        self.dismiss_overlay();
        self.begin_mutation("Deleting…", MutationKind::DeletePermanent { entry })
    }

    pub fn apply_mutation_result(&mut self, result: MutationResult) -> Option<ReloadBatch> {
        self.mutation_in_flight = false;
        if let Some(spent) = result.clear_clipboard_if_matches
            && self.clipboard.as_ref() == Some(&spent)
        {
            self.clipboard = None;
            self.cut_identity_pending = None;
        }
        self.status = result.status;
        self.error = result.error;
        if result.should_reload && !self.quit_requested {
            let target = result.prefer_select.map(|path| (result.pane_id, path));
            Some(self.reload_all_targeting(target))
        } else {
            None
        }
    }

    pub fn submit_prompt(&mut self, value: String) -> PromptSubmitAction {
        if matches!(self.prompt, Some(PromptMode::Rename(_) | PromptMode::NewFolder(_))) && self.mutation_in_flight {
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
        if matches!(self.overlay, Some(Overlay::QuickPreview(_, _))) {
            self.dismiss_overlay();
            return None;
        }
        let entry = self.pane().selected_entry().cloned()?;
        self.open_quick_preview_for(entry)
    }

    pub fn open_quick_preview_for(&mut self, entry: Entry) -> Option<QuickPreviewJob> {
        let needs_text_load = entry.is_dir || entry.is_previewable_text();
        if needs_text_load {
            self.quick_preview_gen = self.quick_preview_gen.wrapping_add(1);
            self.overlay = Some(Overlay::QuickPreview(entry.clone(), QuickPreviewContent::Loading));
            Some(QuickPreviewJob {
                generation: self.quick_preview_gen,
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
        let (mut ctrl, init) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            launcher.clone(),
        );
        assert!(ctrl.apply_initial_open(init.run()));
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
        let (mut ctrl_err, init_err) = FilesController::new(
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
    fn mutation_workflows_run_off_thread_and_preserve_prompts_when_busy() {
        let dir = TempDir::new("mutations");
        let sub = dir.path().join("dest");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("notes.txt");
        fs::write(&file, "hello").unwrap();
        let trash = dir.path().join(".Trash");

        let (mut ctrl, init) = FilesController::new(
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
        assert!(ctrl.mutation_in_flight);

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
        assert!(!ctrl.mutation_in_flight);
        assert_eq!(ctrl.status.as_deref(), Some("Created folder alpha"));
        drain_reload(&mut ctrl, reload);
        assert_eq!(ctrl.pane().selected_entry().unwrap().name, "alpha");

        // Select notes.txt, cut it, navigate into dest, and paste.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        let cut_job = ctrl.cut_selected().unwrap();
        assert!(ctrl.apply_cut_identity(cut_job.run()));
        assert!(ctrl.clipboard.as_ref().unwrap().identity.is_some());

        let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
        ctrl.apply_pane_load(nav.run());
        let paste_job = ctrl.start_paste().unwrap();
        let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(ctrl.clipboard.is_none(), "spent cut clears clipboard");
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

        let (mut ctrl, init) = FilesController::new(dir.path().to_path_buf(), saved, child.clone(), MockLauncher::ok());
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
    fn stale_cut_paste_is_refused_and_path_prompt_resolves_off_thread() {
        let dir = TempDir::new("stale-cut");
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("doc.txt");
        fs::write(&file, "v1").unwrap();

        let (mut ctrl, init) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // Cut doc.txt, finish recording its cut-time identity, then replace it on disk before pasting.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "doc.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        let cut_job = ctrl.cut_selected().unwrap();
        assert!(ctrl.apply_cut_identity(cut_job.run()));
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
        let paste_job = ctrl.start_paste().unwrap();
        assert!(ctrl.apply_mutation_result(paste_job.run()).is_none());
        assert!(ctrl.clipboard.is_none());
        assert!(ctrl.error.as_deref().unwrap().contains("not what was cut"));
        assert!(file.exists());
        assert!(!sub.join("doc.txt").exists());
    }

    #[test]
    fn cut_captures_identity_at_cut_time_after_external_atomic_save() {
        let dir = TempDir::new("cut-live-id");
        let sub = dir.path().join("dest");
        fs::create_dir(&sub).unwrap();
        let file = dir.path().join("draft.txt");
        fs::write(&file, "v1").unwrap();

        let (mut ctrl, init) = FilesController::new(
            dir.path().to_path_buf(),
            SavedState::default(),
            dir.path().to_path_buf(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());

        // External editor atomic-saves draft.txt (new inode) after the folder was listed.
        fs::write(dir.path().join("draft.txt.tmp"), "v2").unwrap();
        fs::rename(dir.path().join("draft.txt.tmp"), &file).unwrap();

        // Cutting after the save records the live inode off-thread, so paste succeeds.
        let idx = ctrl.pane().entries.iter().position(|e| e.name == "draft.txt").unwrap();
        ctrl.pane_mut().selected = Some(idx);
        let cut_job = ctrl.cut_selected().unwrap();
        // While identity lookup is pending, paste waits rather than using a stale listing inode.
        assert!(ctrl.start_paste().is_none());
        assert!(ctrl.apply_cut_identity(cut_job.run()));

        let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
        ctrl.apply_pane_load(nav.run());
        let paste_job = ctrl.start_paste().unwrap();
        let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        assert!(!file.exists());
        assert_eq!(fs::read_to_string(sub.join("draft.txt")).unwrap(), "v2");
    }

    #[test]
    fn context_menu_actions_target_captured_entry_across_in_flight_reload() {
        let dir = TempDir::new("ctx-target");
        let file_a = dir.path().join("a.txt");
        let file_b = dir.path().join("b.txt");
        fs::write(&file_a, "a").unwrap();
        fs::write(&file_b, "b").unwrap();

        let (mut ctrl, init) = FilesController::new(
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

        // Even if selection moves back to A, invoking context-menu actions on captured B acts on B.
        ctrl.pane_mut().selected = Some(idx_a);
        ctrl.copy_entry(entry_b.clone());
        assert_eq!(
            ctrl.clipboard.as_ref().map(|c| c.path.as_path()),
            Some(file_b.as_path())
        );
        let cut_b = ctrl.cut_entry(entry_b.clone()).unwrap();
        assert!(ctrl.apply_cut_identity(cut_b.run()));
        assert_eq!(
            ctrl.clipboard.as_ref().map(|c| c.path.as_path()),
            Some(file_b.as_path())
        );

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

        let (mut ctrl, init) = FilesController::new(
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
        let (mut ctrl, init) = FilesController::new(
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

        let (mut ctrl, init) = FilesController::new(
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

        let (mut ctrl, init) = FilesController::new(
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
}
