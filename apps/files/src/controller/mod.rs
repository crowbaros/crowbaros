// SPDX-License-Identifier: MIT
//! Pure-Rust application state coordinator and background job definitions for Files.
//!
//! All disk I/O, directory scanning, image-header probing, text preview loading, filesystem
//! mutations, and external process launches are modeled as typed `*Job` values executed off the UI
//! thread and applied back with generation checks. `Render::render()` only reads cached snapshots.

mod jobs;
mod open_with;
#[cfg(test)]
pub(crate) mod tests;
mod wallpaper;

pub(crate) use jobs::*;
pub(crate) use open_with::OpenWithJob;

use crate::{
    cache::{ColumnsCache, ImageProbeCache, TextPreviewCache},
    fs_model::{self, Entry, SidebarEntry, SortField, SortOrder, archive},
    launcher::ExternalLauncher,
    photo::{PhotoJob, PhotoPreview},
    state::{
        ClipboardOp, FileClipboard, FileSelection, FolderChoices, FolderMenu, ListingOptions, Location, MenuAnchor,
        Overlay, Pane, PromptMode, QuickPreviewContent, SavedState, ViewMode,
    },
};
use jobs::{BUSY_MUTATION_ERROR, LaunchKind, MutationKind};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

pub(crate) enum OpenEntryAction {
    Navigate(PaneLoadJob),
    Mutation(MutationJob),
    Launch(LaunchJob),
    Busy,
}

pub(crate) enum PromptSubmitAction {
    None,
    ResolvePath(PathResolveJob),
    Navigate(PaneLoadJob),
    Mutation(MutationJob),
}

pub(crate) struct FilesController {
    pub(crate) home: PathBuf,
    pub(crate) saved: SavedState,
    pub(crate) sort_field: SortField,
    pub(crate) sort_order: SortOrder,
    pub(crate) panes: Vec<Pane>,
    pub(crate) active_pane: usize,
    next_pane_id: u64,
    pub(crate) home_dirs: Vec<SidebarEntry>,
    pub(crate) drives: Vec<SidebarEntry>,
    pub(crate) clipboard: Option<Rc<FileSelection>>,
    pending_cut: Option<Rc<FileSelection>>,
    pub(crate) prompt: Option<PromptMode>,
    pub(crate) prompt_pane: usize,
    pub(crate) overlay: Option<Overlay>,
    pub(crate) status: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) columns_cache: ColumnsCache,
    pub(crate) image_probe: ImageProbeCache,
    pub(crate) inspector_preview: TextPreviewCache,
    pub(crate) photo: PhotoPreview,
    pub(crate) grid_thumbnails: Vec<HashSet<PathBuf>>,
    images_on_screen: HashSet<PathBuf>,
    app_icons_on_screen: HashSet<String>,
    quick_preview_gen: u64,
    open_with_gen: u64,
    sidebar_gen: u64,
    path_resolve_gen: u64,
    initial_open_pending: Option<(u64, u64)>,
    pub(crate) active_operation: Option<&'static str>,
    pub(crate) archive_progress: Option<Arc<archive::Progress>>,
    pub(crate) quit_requested: bool,
    launcher: Arc<dyn ExternalLauncher>,
    trash_root_override: Option<PathBuf>,
}

impl FilesController {
    /// Construct the controller and return independent startup jobs for the primary pane and
    /// sidebar without doing any synchronous directory listing on the calling thread (so a hung
    /// sidebar mount never blocks the primary pane from opening).
    pub(crate) fn new(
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
            clipboard: None,
            pending_cut: None,
            prompt: None,
            prompt_pane: 0,
            overlay: None,
            status: None,
            error: startup_error,
            columns_cache: ColumnsCache::default(),
            image_probe: ImageProbeCache::default(),
            inspector_preview: TextPreviewCache::default(),
            photo: PhotoPreview::default(),
            grid_thumbnails: Vec::new(),
            images_on_screen: HashSet::new(),
            app_icons_on_screen: HashSet::new(),
            quick_preview_gen: 0,
            open_with_gen: 0,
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

    pub(crate) fn pane(&self) -> &Pane {
        &self.panes[self.active_pane]
    }

    pub(crate) fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.active_pane]
    }

    pub(crate) fn columns_folder(&self, pane_idx: usize) -> Option<&Path> {
        match (self.saved.view_mode, &self.panes[pane_idx].location) {
            (ViewMode::Columns, Location::Directory(dir)) => Some(dir),
            _ => None,
        }
    }

    fn listing_options(&self) -> ListingOptions {
        ListingOptions {
            show_hidden: self.saved.show_hidden,
            sort_field: self.sort_field,
            sort_order: self.sort_order,
        }
    }

    pub(crate) fn clear_notices(&mut self) {
        self.status = None;
        self.error = None;
    }

    pub(crate) fn dismiss_overlay(&mut self) {
        if matches!(self.overlay, Some(Overlay::QuickPreview(_, _))) {
            self.quick_preview_gen = self.quick_preview_gen.wrapping_add(1);
        }
        self.overlay = None;
    }

    pub(crate) fn toggle_simple_overlay(&mut self, target: Overlay) {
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

    pub(crate) fn show_confirm_delete(&mut self, entry: Entry) {
        self.dismiss_overlay();
        self.overlay = Some(Overlay::ConfirmDelete(entry));
    }

    pub(crate) fn show_context_menu(&mut self, entry: Entry, anchor: MenuAnchor) {
        self.dismiss_overlay();
        self.overlay = Some(Overlay::ContextMenu(entry, anchor));
    }

    pub(crate) fn show_folder_menu(&mut self, anchor: MenuAnchor, can_paste: bool) {
        self.dismiss_overlay();
        self.overlay = Some(Overlay::FolderMenu(FolderMenu {
            anchor,
            in_folder: self.pane().shows_folder(),
            can_paste,
            choices: None,
        }));
    }

    pub(crate) fn show_folder_choices(&mut self, choices: FolderChoices) {
        if let Some(Overlay::FolderMenu(menu)) = &mut self.overlay {
            menu.choices = Some(choices);
        }
    }

    pub(crate) fn leave_folder_choices(&mut self) -> Option<FolderChoices> {
        match &mut self.overlay {
            Some(Overlay::FolderMenu(menu)) => menu.choices.take(),
            _ => None,
        }
    }

    pub(crate) fn invalidate_path_resolve(&mut self) {
        self.path_resolve_gen = self.path_resolve_gen.wrapping_add(1);
    }

    pub(crate) fn begin_prompt(&mut self, mode: PromptMode) {
        self.dismiss_overlay();
        self.clear_notices();
        self.invalidate_path_resolve();
        self.prompt = Some(mode);
        self.prompt_pane = self.active_pane;
    }

    pub(crate) fn cancel_prompt(&mut self) -> bool {
        if self.prompt.take().is_some() {
            self.invalidate_path_resolve();
            true
        } else {
            false
        }
    }

    pub(crate) fn visible_clipboard(&self) -> &[FileClipboard] {
        self.clipboard.as_deref().map_or(&[], FileSelection::visible)
    }

    pub(crate) fn dismiss_notice(&mut self) {
        if let Some(selection) = &self.clipboard {
            selection.dismiss();
        }
        self.clear_notices();
    }

    pub(crate) fn unverify_offscreen_selected_image(&mut self) {
        if self.saved.show_inspector
            && let Some(entry) = self.pane().selected_entry()
            && entry.is_previewable_image()
            && !self.images_on_screen.contains(&entry.path)
        {
            let path = entry.path.clone();
            self.image_probe.unverify(&path);
        }
    }

    pub(crate) fn select_entry(&mut self, pane_idx: usize, row_idx: usize, toggle: bool, range: bool) {
        self.active_pane = pane_idx;
        self.dismiss_overlay();
        self.panes[pane_idx].select(row_idx, toggle, range);
        self.unverify_offscreen_selected_image();
    }

    pub(crate) fn open_context_menu_for(&mut self, pane_idx: usize, row_idx: usize, entry: Entry, anchor: MenuAnchor) {
        self.active_pane = pane_idx;
        if self.panes[pane_idx].is_selected(row_idx) {
            self.panes[pane_idx].selected = Some(row_idx);
        } else {
            self.panes[pane_idx].select(row_idx, false, false);
        }
        self.unverify_offscreen_selected_image();
        self.show_context_menu(entry, anchor);
    }

    pub(crate) fn activate_pane(&mut self, pane_idx: usize) {
        self.active_pane = pane_idx;
        self.unverify_offscreen_selected_image();
    }

    /// Apply the startup open result. Returns `(changed, follow_up_reload)` where
    /// `follow_up_reload` is `Some(job)` if sort order or hidden-file visibility changed while
    /// startup was still loading.
    pub(crate) fn apply_initial_open(&mut self, result: InitialOpenResult) -> (bool, Option<PaneLoadJob>) {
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
            // Preserve user selection changes during the follow-up reload once the initial target is selected.
            let prefer = if selected_target { None } else { result.select_file };
            let next_gen = self.panes[idx].begin_reload(prefer);
            Some(self.pane_load_job(&self.panes[idx], next_gen))
        } else {
            None
        };
        (true, follow_up)
    }

    pub(crate) fn recover_initial_open_panic(&mut self) {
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
        self.invalidate_path_resolve();
        self.pane_load_job(self.pane(), generation)
    }

    pub(crate) fn navigate_active(&mut self, target: Location, select_path: Option<PathBuf>) -> PaneLoadJob {
        self.clear_notices();
        let generation = self.pane_mut().navigate(target, select_path);
        self.finish_history_nav(generation)
    }

    pub(crate) fn go_back(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_back()?;
        Some(self.finish_history_nav(generation))
    }

    pub(crate) fn go_forward(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_forward()?;
        Some(self.finish_history_nav(generation))
    }

    pub(crate) fn go_up(&mut self) -> Option<PaneLoadJob> {
        let generation = self.pane_mut().go_up()?;
        Some(self.finish_history_nav(generation))
    }

    pub(crate) fn reload_all(&mut self, prefer_select: Option<PathBuf>) -> ReloadBatch {
        let target = prefer_select.map(|path| (self.pane().id, path));
        self.reload_all_targeting(target)
    }

    fn reload_all_targeting(&mut self, target: Option<(u64, PathBuf)>) -> ReloadBatch {
        let mut pane_jobs = Vec::with_capacity(self.panes.len());
        let home = self.home.clone();
        let listing = self.listing_options();
        let initial_pending = self.initial_open_pending;
        for pane in &mut self.panes {
            // Let InitialOpenJob finish resolving a file argument before reloads read this pane.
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
        self.photo.recheck();
        ReloadBatch { pane_jobs, sidebar_job }
    }

    pub(crate) fn apply_pane_load(&mut self, result: PaneLoadResult) -> bool {
        let Some(idx) = self.panes.iter().position(|p| p.id == result.pane_id) else {
            return false;
        };
        if !self.panes[idx].apply_load(result.generation, result.entries) {
            return false;
        }
        // Re-probe newly loaded off-screen images so stale verification from another pane cannot authorize a decode.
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

    pub(crate) fn apply_sidebar_load(&mut self, result: SidebarLoadResult) -> bool {
        if result.generation != self.sidebar_gen {
            return false;
        }
        self.home_dirs = result.home_dirs;
        self.drives = result.drives;
        true
    }

    pub(crate) fn set_view_mode(&mut self, mode: ViewMode) -> SavedState {
        self.saved.view_mode = mode;
        self.dismiss_overlay();
        self.saved.clone()
    }

    pub(crate) fn set_sort(&mut self, field: SortField) -> ReloadBatch {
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

    pub(crate) fn toggle_hidden(&mut self) -> (SavedState, ReloadBatch) {
        self.saved.show_hidden = !self.saved.show_hidden;
        let snapshot = self.saved.clone();
        let batch = self.reload_all(None);
        (snapshot, batch)
    }

    pub(crate) fn toggle_inspector(&mut self) -> SavedState {
        self.saved.show_inspector = !self.saved.show_inspector;
        if self.saved.show_inspector {
            self.unverify_offscreen_selected_image();
        }
        self.saved.clone()
    }

    /// Toggle split-pane mode. Returns `Some(PaneLoadJob)` when a second pane was created.
    pub(crate) fn toggle_split(&mut self) -> Option<PaneLoadJob> {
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
                .map_or_else(|| self.home.clone(), Path::to_path_buf);
            let id = self.next_pane_id;
            self.next_pane_id += 1;
            let mut second = Pane::new(id, dir);
            second.select_first_on_load = self.pane().select_first_on_load;
            let generation = second.begin_reload(None);
            let job = self.pane_load_job(&second, generation);
            self.panes.push(second);
            self.active_pane = 1;
            Some(job)
        }
    }

    pub(crate) fn toggle_pin_current(&mut self, target_dir: Option<PathBuf>) -> Option<SavedState> {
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
        self.clear_notices();
        let items = self
            .pane()
            .selection_or(&entry)
            .into_iter()
            .map(|item| FileClipboard {
                op,
                path: item.path.clone(),
                identity: item.identity,
            })
            .collect();
        self.clipboard = Some(Rc::new(FileSelection::new(items)));
        true
    }

    pub(crate) fn copy_entry(&mut self, entry: Entry) {
        self.put_on_clipboard(entry, ClipboardOp::Copy);
    }

    pub(crate) fn copy_selected(&mut self) -> bool {
        self.pane()
            .selected_entry()
            .cloned()
            .is_some_and(|entry| self.put_on_clipboard(entry, ClipboardOp::Copy))
    }

    pub(crate) fn cut_entry(&mut self, entry: Entry) -> bool {
        self.put_on_clipboard(entry, ClipboardOp::Cut)
    }

    pub(crate) fn cut_selected(&mut self) -> bool {
        self.pane()
            .selected_entry()
            .cloned()
            .is_some_and(|entry| self.cut_entry(entry))
    }

    pub(crate) fn copy_full_path(&mut self, entry: &Entry) -> Option<String> {
        let pane = self.pane();
        if pane.location.is_trash() {
            return None;
        }
        let entries = pane.selection_or(entry);
        let text = crate::transfer::full_paths(entries.iter().map(|item| item.path.as_path()));
        let subject = match entries.as_slice() {
            [item] => format!("the full path of “{}”", item.name),
            items => format!("{} full paths", items.len()),
        };
        self.clear_notices();
        match text {
            Ok(text) => {
                self.clipboard = None;
                self.status = Some(format!("Copied {subject}"));
                Some(text)
            }
            Err(reason) => {
                self.error = Some(reason);
                None
            }
        }
    }

    /// Ask whether the app may quit now. Returns `true` if no file mutation or preference save is
    /// in flight; otherwise records a deferred quit so closing completes as soon as the active
    /// writes finish.
    pub(crate) fn request_quit(&mut self, save_pending: bool) -> bool {
        if self.active_operation.is_none() && !save_pending {
            return true;
        }
        self.quit_requested = true;
        if self.active_operation.is_some() {
            self.active_operation = Some("Finishing current file operation before closing…");
        }
        false
    }

    pub(crate) fn should_finish_quit(&self, save_pending: bool) -> bool {
        self.quit_requested && self.active_operation.is_none() && !save_pending
    }

    /// Recover from a panicked mutation worker, returning a reload batch (unless quitting) because
    /// the disk may already have changed partway through the operation.
    pub(crate) fn recover_mutation_panic(&mut self) -> Option<ReloadBatch> {
        if let Some(cut) = self.pending_cut.take() {
            cut.dismiss();
        }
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

    pub(crate) fn start_copy_paths(&mut self, sources: &[PathBuf], dst_dir: PathBuf) -> Option<MutationJob> {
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

    fn paste_destination(&mut self) -> Option<PathBuf> {
        let destination = self.pane().location.directory().map(Path::to_path_buf);
        if destination.is_none() {
            self.error = Some("Switch to a folder to paste here.".into());
        }
        destination
    }

    pub(crate) fn start_local_cut(&mut self, cut: Rc<FileSelection>, revision: u64) -> Option<MutationJob> {
        if !cut.is_cut() || !cut.can_paste() {
            self.error = Some("These files are no longer cut. Cut them again to move them.".into());
            return None;
        }
        let dst_dir = self.paste_destination()?;
        let job = self.begin_mutation(
            "Moving…",
            MutationKind::MoveCuts {
                clips: cut.items().clone(),
                revision,
                dst_dir,
            },
        )?;
        self.pending_cut = Some(cut);
        Some(job)
    }

    pub(crate) fn start_clipboard_read(
        &mut self,
        offer: crate::transfer::ClipboardOffer,
        revision: u64,
    ) -> Option<MutationJob> {
        let dst_dir = self.paste_destination()?;
        self.begin_mutation(
            "Pasting…",
            MutationKind::ReadClipboard {
                offer,
                revision,
                dst_dir,
            },
        )
    }

    pub(crate) fn start_archive(&mut self, action: archive::Action, sources: Vec<PathBuf>) -> Option<MutationJob> {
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

    pub(crate) fn start_duplicate_entry(&mut self, entry: Entry) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            return None;
        }
        self.begin_mutation("Duplicating…", MutationKind::Duplicate { src: entry.path })
    }

    pub(crate) fn start_duplicate(&mut self) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            return None;
        }
        let entry = self.pane().selected_entry().cloned()?;
        self.start_duplicate_entry(entry)
    }

    pub(crate) fn start_trash(&mut self, entry: Entry) -> Option<MutationJob> {
        if self.pane().location.is_trash() {
            self.clear_notices();
            self.show_confirm_delete(entry);
            return None;
        }
        let trash_root = self.trash_root_override.clone();
        self.begin_mutation("Moving to Trash…", MutationKind::Trash { entry, trash_root })
    }

    pub(crate) fn start_restore(&mut self, entry: Entry) -> Option<MutationJob> {
        let trash_root = self.trash_root_override.clone();
        self.begin_mutation("Restoring…", MutationKind::Restore { entry, trash_root })
    }

    pub(crate) fn start_delete_permanent(&mut self, entry: Entry) -> Option<MutationJob> {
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

    pub(crate) fn apply_mutation_result(&mut self, result: MutationResult) -> Option<ReloadBatch> {
        self.active_operation = None;
        self.archive_progress = None;
        if let Some(cut) = self.pending_cut.take()
            && result.spent_selection.is_some()
        {
            cut.dismiss();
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

    pub(crate) fn submit_prompt(&mut self, value: String) -> PromptSubmitAction {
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
                    .map_or_else(|| self.home.clone(), Path::to_path_buf);
                self.invalidate_path_resolve();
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
                    .map_or_else(|| self.home.clone(), Path::to_path_buf);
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

    fn current_resolution(&self, result: &PathResolveResult) -> bool {
        result.generation == self.path_resolve_gen && result.pane_id == self.pane().id && self.prompt.is_none()
    }

    pub(crate) fn resolved_file<'a>(&self, result: &'a PathResolveResult) -> Option<&'a Path> {
        if self.current_resolution(result)
            && let PathResolveOutcome::File { file, .. } = &result.outcome
        {
            return Some(file);
        }
        None
    }

    pub(crate) fn apply_path_resolve(&mut self, result: PathResolveResult) -> Option<PaneLoadJob> {
        if !self.current_resolution(&result) {
            return None;
        }
        match result.outcome {
            PathResolveOutcome::Directory(dir) => Some(self.navigate_active(Location::Directory(dir), None)),
            PathResolveOutcome::File { parent, file } => {
                Some(self.navigate_active(Location::Directory(parent), Some(file)))
            }
            PathResolveOutcome::Invalid(message) => {
                self.error = Some(message);
                None
            }
            PathResolveOutcome::Missing(resolved) => {
                self.error = Some(format!("Path does not exist: {}", resolved.display()));
                None
            }
        }
    }

    pub(crate) fn open_entry(&mut self, entry: Entry) -> OpenEntryAction {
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

    pub(crate) fn theme_picture(&self, picking: bool) -> Option<ThemePicture> {
        let pane = self.pane();
        if picking
            || self.quit_requested
            || self.active_operation.is_some()
            || self.prompt.is_some()
            || pane.location.is_trash()
            || pane.loading
        {
            return None;
        }
        let selected = pane.single_selection()?;
        match &self.overlay {
            None => (),
            Some(Overlay::ContextMenu(shown, _)) if shown == selected => (),
            _ => return None,
        }
        ThemePicture::selected(selected, self.image_probe.verified_fingerprint(&selected.path))
    }

    pub(crate) fn create_theme(&mut self, picture: ThemePicture) -> LaunchJob {
        self.clear_notices();
        self.dismiss_overlay();
        LaunchJob {
            launcher: Arc::clone(&self.launcher),
            kind: LaunchKind::CreateTheme(picture),
        }
    }

    pub(crate) fn quote(&self) -> Result<crowbar_ui::quote::QuoteRequest, String> {
        let pane = self.pane();
        if pane.location.is_trash() || pane.loading {
            return Err("Choose a file or folder in an open location.".into());
        }
        let entries = pane.selected_entries();
        if entries.is_empty() {
            return crowbar_ui::quote::paths("com.crowbaros.Files", pane.location.directory());
        }
        crowbar_ui::quote::paths("com.crowbaros.Files", entries.iter().map(|entry| entry.path.as_path()))
    }

    pub(crate) fn quote_folder(&self) -> Result<crowbar_ui::quote::QuoteRequest, String> {
        crowbar_ui::quote::paths("com.crowbaros.Files", self.pane().location.directory())
    }

    pub(crate) fn transfer_paths(&self, picker: bool) -> Result<Vec<PathBuf>, String> {
        if picker || self.pane().location.is_trash() || self.pane().loading {
            return Err("Send to device is unavailable here.".into());
        }
        let paths = self
            .pane()
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return Err("Select a file or folder to send.".into());
        }
        Ok(paths)
    }

    pub(crate) fn start_transfer(&mut self, picker: bool) -> Option<LaunchJob> {
        self.clear_notices();
        let paths = match self.transfer_paths(picker) {
            Ok(paths) => paths,
            Err(message) => {
                self.error = Some(message);
                return None;
            }
        };
        Some(LaunchJob {
            launcher: Arc::clone(&self.launcher),
            kind: LaunchKind::SendToDevice(paths),
        })
    }

    pub(crate) fn open_terminal_here(&mut self) -> LaunchJob {
        let dir = self
            .pane()
            .location
            .directory()
            .map_or_else(|| self.home.clone(), Path::to_path_buf);
        self.clear_notices();
        LaunchJob {
            launcher: Arc::clone(&self.launcher),
            kind: LaunchKind::OpenTerminal(dir),
        }
    }

    pub(crate) fn apply_launch_result(&mut self, result: LaunchResult) {
        self.status = result.status;
        self.error = result.error;
    }

    pub(crate) fn toggle_quick_preview(&mut self) -> Option<QuickPreviewJob> {
        let entry = match &self.overlay {
            Some(Overlay::QuickPreview(_, _)) => {
                self.dismiss_overlay();
                return None;
            }
            // Preview the menu's captured entry in case a background refresh changed active selection.
            Some(Overlay::ContextMenu(entry, _)) => entry.clone(),
            _ => self.pane().selected_entry().cloned()?,
        };
        self.open_quick_preview_for(entry)
    }

    pub(crate) fn open_quick_preview_for(&mut self, entry: Entry) -> Option<QuickPreviewJob> {
        // Re-probe off-screen images (e.g. over-budget Grid tiles) before authorizing a fresh decode.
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

    pub(crate) fn apply_quick_preview_result(&mut self, result: QuickPreviewResult) -> bool {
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

    pub(crate) fn sync_columns_job(&mut self) -> Option<ColumnsJob> {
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

    pub(crate) fn apply_columns_result(&mut self, result: ColumnsResult) -> bool {
        self.columns_cache.finish(&result.request, result.results)
    }

    pub(crate) fn sync_image_probe_job(&mut self) -> Option<ImageProbeJob> {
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

    pub(crate) fn apply_image_probe_result(&mut self, result: ImageProbeResult) -> bool {
        let panes = &self.panes;
        self.image_probe.finish(&result.request, result.outcomes, || {
            panes
                .iter()
                .flat_map(|pane| pane.entries.iter().map(|e| e.path.clone()))
                .collect()
        })
    }

    pub(crate) fn sync_inspector_preview_job(&mut self) -> Option<TextPreviewJob> {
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

    pub(crate) fn apply_inspector_preview_result(&mut self, result: TextPreviewResult) -> bool {
        self.inspector_preview.finish(&result.request, result.text)
    }

    pub(crate) fn photo_selected(&self) -> bool {
        self.pane().single_selection().is_some_and(Entry::is_photo)
    }

    pub(crate) fn sync_photo_job(&mut self) -> Option<PhotoJob> {
        let entry = match &self.overlay {
            Some(Overlay::QuickPreview(entry, _)) => Some(entry),
            _ if self.saved.show_inspector => self.pane().selected_entry(),
            _ => None,
        };
        let wanted = entry.filter(|entry| entry.is_photo()).map(|entry| entry.path.clone());
        self.photo.set_wanted(wanted.as_deref());
        self.photo.job(&self.launcher)
    }

    /// Pure in-memory check whether the inspector or quick preview may decode this image.
    pub(crate) fn can_preview_image(&self, entry: &Entry) -> bool {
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
    pub(crate) fn plan_image_release(&mut self) -> HashSet<PathBuf> {
        let stale = self.image_probe.take_stale_images();
        let (shown, grid) = self.images_to_show_excluding(&stale);
        self.grid_thumbnails = grid;
        let release = fs_model::images_to_release(&self.images_on_screen, &shown, &stale);
        self.images_on_screen = shown;
        release
    }

    #[cfg(test)]
    pub(crate) fn set_launcher(&mut self, launcher: Arc<dyn ExternalLauncher>) {
        self.launcher = launcher;
    }

    #[cfg(test)]
    pub(crate) fn set_trash_root_override(&mut self, trash: PathBuf) {
        self.trash_root_override = Some(trash);
    }
}
