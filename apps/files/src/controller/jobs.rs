// SPDX-License-Identifier: MIT
//! Pure-Rust application state coordinator and background job definitions for Files.
//!
//! All disk I/O, directory scanning, image-header probing, text preview loading, filesystem
//! mutations, and external process launches are modeled as typed `*Job` values executed off the UI
//! thread and applied back with generation checks. `Render::render()` only reads cached snapshots.

use crate::{
    cache::{ColumnsRequest, ImageProbeRequest, TextPreviewRequest},
    fs_model::{self, Entry, ImageProbeOutcome, SidebarEntry, SortField, SortOrder, archive},
    launcher::ExternalLauncher,
    state::{ClipboardOp, FileClipboard, ListingOptions, Location, load_location_cancellable},
};
use crowbar_actions::open_with::FileApp;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

/// Maximum number of image headers probed per background batch so large folders stay responsive.
pub(crate) const IMAGE_PROBE_BATCH_SIZE: usize = 32;

pub(super) const BUSY_MUTATION_ERROR: &str = "Wait for the current file operation to finish.";

pub(crate) struct InitialOpenJob {
    pub(super) pane_id: u64,
    pub(super) generation: u64,
    pub(super) initial_dir: PathBuf,
    pub(super) home: PathBuf,
    pub(super) listing: ListingOptions,
}

pub(crate) struct InitialOpenResult {
    pub(super) pane_id: u64,
    pub(super) generation: u64,
    pub(super) start_dir: PathBuf,
    pub(super) select_file: Option<PathBuf>,
    pub(super) listing: ListingOptions,
    pub(super) entries: Result<Vec<Entry>, String>,
}

impl InitialOpenResult {
    pub(crate) fn requested_archive(&self) -> Option<&Path> {
        self.select_file.as_deref().filter(|path| archive::supported(path))
    }
}

impl InitialOpenJob {
    pub(crate) fn run(self) -> InitialOpenResult {
        let (start_dir, select_file) = if self.initial_dir.is_dir() {
            (self.initial_dir.clone(), None)
        } else if let Some(parent) = self.initial_dir.parent().filter(|p| p.is_dir()) {
            let select = self.initial_dir.is_file().then(|| self.initial_dir.clone());
            (parent.to_path_buf(), select)
        } else {
            (self.home.clone(), None)
        };
        self.read(start_dir, select_file)
    }

    pub(crate) fn open_folder(self) -> InitialOpenResult {
        let folder = &self.initial_dir;
        if folder.components().any(|part| part == std::path::Component::ParentDir) {
            match folder.canonicalize() {
                Ok(path) => self.read(path, None),
                Err(error) => self.result(
                    folder.clone(),
                    None,
                    Err(format!("Cannot open {}: {error}", folder.display())),
                ),
            }
        } else {
            self.read(folder.clone(), None)
        }
    }

    fn read(&self, start_dir: PathBuf, select_file: Option<PathBuf>) -> InitialOpenResult {
        let entries = fs_model::read_directory_showing(
            &start_dir,
            self.listing.show_hidden,
            self.listing.sort_field,
            self.listing.sort_order,
            &AtomicBool::new(false),
            select_file.as_deref(),
        );
        self.result(start_dir, select_file, entries)
    }

    fn result(
        &self,
        start_dir: PathBuf,
        select_file: Option<PathBuf>,
        entries: Result<Vec<Entry>, String>,
    ) -> InitialOpenResult {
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

pub(crate) struct PaneLoadJob {
    pub(crate) pane_id: u64,
    pub(crate) generation: u64,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(super) location: Location,
    pub(super) home: PathBuf,
    pub(super) listing: ListingOptions,
}

pub(crate) struct PaneLoadResult {
    pub(crate) pane_id: u64,
    pub(crate) generation: u64,
    pub(crate) entries: Result<Vec<Entry>, String>,
}

impl PaneLoadJob {
    pub(crate) fn run(self) -> PaneLoadResult {
        let entries = load_location_cancellable(&self.location, &self.home, self.listing, &self.cancel);
        PaneLoadResult {
            pane_id: self.pane_id,
            generation: self.generation,
            entries,
        }
    }
}

pub(crate) struct SidebarLoadJob {
    pub(super) generation: u64,
    pub(super) home: PathBuf,
}

pub(crate) struct SidebarLoadResult {
    pub(super) generation: u64,
    pub(super) home_dirs: Vec<SidebarEntry>,
    pub(super) drives: Vec<SidebarEntry>,
}

impl SidebarLoadJob {
    pub(crate) fn run(self) -> SidebarLoadResult {
        SidebarLoadResult {
            generation: self.generation,
            home_dirs: fs_model::home_folders(&self.home),
            drives: fs_model::drives(),
        }
    }
}

pub(crate) struct ReloadBatch {
    pub(crate) pane_jobs: Vec<PaneLoadJob>,
    pub(crate) sidebar_job: SidebarLoadJob,
}

pub(crate) struct PathResolveJob {
    pub(super) pane_id: u64,
    pub(super) generation: u64,
    pub(super) raw: String,
    pub(super) home: PathBuf,
    pub(super) current: PathBuf,
}

pub(crate) enum PathResolveOutcome {
    Directory(PathBuf),
    File { parent: PathBuf, file: PathBuf },
    Missing(PathBuf),
    Invalid(String),
}

pub(crate) struct PathResolveResult {
    pub(super) pane_id: u64,
    pub(super) generation: u64,
    pub(super) outcome: PathResolveOutcome,
}

impl PathResolveJob {
    pub(crate) fn run(self, picking: bool) -> PathResolveResult {
        let path = if picking {
            fs_model::picker_path(&self.raw, &self.home, &self.current)
        } else {
            Ok(fs_model::expand_path(&self.raw, &self.home, &self.current))
        };
        let outcome = match path {
            Err(error) => PathResolveOutcome::Invalid(error.to_string()),
            Ok(resolved) => {
                if resolved.is_dir() {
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
                }
            }
        };
        PathResolveResult {
            pane_id: self.pane_id,
            generation: self.generation,
            outcome,
        }
    }
}

pub(crate) struct ColumnsJob {
    pub(super) request: ColumnsRequest,
    pub(super) listing: ListingOptions,
}

pub(crate) struct ColumnsResult {
    pub(super) request: ColumnsRequest,
    pub(super) results: Vec<(PathBuf, Result<Vec<Entry>, String>)>,
}

impl ColumnsJob {
    pub(crate) fn request(&self) -> ColumnsRequest {
        self.request.clone()
    }

    pub(crate) fn run(self) -> ColumnsResult {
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

pub(crate) struct ImageProbeJob {
    pub(super) request: ImageProbeRequest,
}

pub(crate) struct ImageProbeResult {
    pub(super) request: ImageProbeRequest,
    pub(super) outcomes: Vec<ImageProbeOutcome>,
}

impl ImageProbeJob {
    pub(crate) fn request(&self) -> ImageProbeRequest {
        self.request.clone()
    }

    pub(crate) fn run(self) -> ImageProbeResult {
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

pub(crate) struct TextPreviewJob {
    pub(super) request: TextPreviewRequest,
}

pub(crate) struct TextPreviewResult {
    pub(super) request: TextPreviewRequest,
    pub(super) text: Option<String>,
}

impl TextPreviewJob {
    pub(crate) fn request(&self) -> TextPreviewRequest {
        self.request.clone()
    }

    pub(crate) fn run(self) -> TextPreviewResult {
        let text = fs_model::read_text_preview(&self.request.path, 4096, 14);
        TextPreviewResult {
            request: self.request,
            text,
        }
    }
}

pub(crate) struct QuickPreviewJob {
    pub(crate) generation: u64,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) entry: Entry,
    pub(super) show_hidden: bool,
}

pub(crate) struct QuickPreviewResult {
    pub(super) generation: u64,
    pub(super) path: PathBuf,
    pub(super) text: Option<String>,
}

impl QuickPreviewResult {
    pub(crate) fn failed(generation: u64, path: PathBuf) -> Self {
        Self {
            generation,
            path,
            text: None,
        }
    }
}

impl QuickPreviewJob {
    pub(crate) fn run(self) -> QuickPreviewResult {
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

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ThemePicture {
    path: PathBuf,
    identity: (u64, u64),
    size: u64,
    modified: Option<std::time::SystemTime>,
    preview: Option<fs_model::ImageFingerprint>,
}

impl ThemePicture {
    pub(super) fn selected(entry: &Entry, preview: Option<fs_model::ImageFingerprint>) -> Option<Self> {
        if !entry.is_theme_picture() {
            return None;
        }
        Some(Self {
            path: entry.path.clone(),
            identity: entry.identity?,
            size: entry.size,
            modified: entry.modified,
            preview,
        })
    }

    pub(super) fn launch_args(&self) -> Result<crowbar_actions::apps::AppsStartArgs, String> {
        let changed = "The picture changed. Refresh Files and select it again.";
        let metadata = std::fs::symlink_metadata(&self.path).map_err(|_| changed)?;
        let current = fs_model::image_fingerprint(&metadata);
        if !metadata.is_file()
            || self.identity != (current.0, current.1)
            || self.size != current.2
            || self.modified != current.3
            || self.preview.is_some_and(|shown| shown != current)
        {
            return Err(changed.into());
        }
        let file = self
            .path
            .to_str()
            .ok_or("Open this picture with the picker in Theme Studio.")?;
        Ok(crowbar_actions::apps::AppsStartArgs {
            id: "com.crowbaros.ThemeStudio.desktop".into(),
            files: vec![file.to_owned()],
            link: None,
            start_for: None,
        })
    }
}

pub(super) fn displayable(paths: Vec<PathBuf>) -> Result<Vec<String>, String> {
    paths
        .into_iter()
        .map(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| "Choose files with displayable paths.".to_owned())
        })
        .collect()
}

pub(super) enum LaunchKind {
    CreateTheme(ThemePicture),
    SendToDevice(Vec<PathBuf>),
    OpenFile(PathBuf),
    OpenWith {
        app: FileApp,
        files: Vec<String>,
        subject: String,
    },
    OpenDefaultApps,
    OpenTerminal(PathBuf),
}

pub(crate) struct LaunchJob {
    pub(super) launcher: Arc<dyn ExternalLauncher>,
    pub(super) kind: LaunchKind,
}

pub(crate) struct LaunchResult {
    pub(super) status: Option<String>,
    pub(super) error: Option<String>,
}

impl LaunchJob {
    pub(crate) fn run(self) -> LaunchResult {
        let result = match self.kind {
            LaunchKind::OpenFile(path) => self
                .launcher
                .open_file(&path)
                .map(|()| format!("Opened {}", path.file_name().and_then(|n| n.to_str()).unwrap_or("file"))),
            LaunchKind::OpenWith { app, files, subject } => self
                .launcher
                .open_with(&app.id, &files)
                .map(|()| format!("Opened {subject} in {}", app.name))
                .map_err(|error| format!("Could not open {subject} in {}. {error}", app.name)),
            LaunchKind::OpenDefaultApps => self
                .launcher
                .open_default_apps()
                .map(|()| "Opened Default Apps in Studio Settings".into()),
            LaunchKind::OpenTerminal(dir) => self.launcher.open_terminal(&dir).map(|()| "Opened terminal".into()),
            LaunchKind::SendToDevice(paths) => displayable(paths)
                .and_then(|files| {
                    self.launcher.open_transfer(&crowbar_actions::apps::AppsStartArgs {
                        id: "com.crowbaros.Transfer.desktop".into(),
                        files,
                        link: None,
                        start_for: None,
                    })
                })
                .map(|()| "Opened Transfer".into()),
            LaunchKind::CreateTheme(picture) => picture
                .launch_args()
                .and_then(|args| self.launcher.open_theme_studio(&args))
                .map(|()| "Opened picture in Theme Studio.".into()),
        };
        match result {
            Ok(message) => LaunchResult {
                status: Some(message),
                error: None,
            },
            Err(error) => LaunchResult {
                status: None,
                error: Some(error),
            },
        }
    }
}

pub(super) enum MutationKind {
    MoveCuts {
        clips: Arc<[FileClipboard]>,
        revision: u64,
        dst_dir: PathBuf,
    },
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

pub(crate) struct MutationJob {
    pub(super) pane_id: u64,
    pub(super) kind: MutationKind,
    pub(super) home: PathBuf,
}

pub(crate) struct MutationResult {
    pub(super) pane_id: u64,
    pub(super) status: Option<String>,
    pub(super) error: Option<String>,
    pub(super) prefer_select: Option<PathBuf>,
    pub(super) open_extracted: Option<(u64, PathBuf)>,
    pub(crate) spent_selection: Option<u64>,
}

impl MutationResult {
    fn ok(pane_id: u64, status: String, prefer_select: Option<PathBuf>) -> Self {
        Self {
            pane_id,
            status: Some(status),
            error: None,
            prefer_select,
            open_extracted: None,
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

fn move_cuts(pane_id: u64, clips: &[FileClipboard], dst_dir: &Path, revision: u64) -> MutationResult {
    let count = clips.len();
    let mut last = None;
    let mut moves = fs_model::Moves::default();
    let mut moved = 0;
    let mut failed = None;
    for clip in clips {
        let current = fs_model::item_identity(&clip.path);
        let outcome = if current.is_some() && clip.may_paste(current) {
            moves
                .add(&clip.path, dst_dir)
                .map_err(|failure| (failure.message, failure.copied))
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
            Err(failure) => {
                failed = Some(failure);
                break;
            }
        }
        moved += 1;
    }
    if let Err(failure) = moves.finish()
        && failed.is_none()
    {
        failed = Some((failure.message, failure.copied));
    }
    if let Some((error, spent)) = failed {
        let mut failure = MutationResult::err(pane_id, format!("Moved {moved} of {count} items. {error}"));
        if spent || moved > 0 {
            failure.spent_selection = Some(revision);
        }
        return failure;
    }
    let mut result = MutationResult::ok(
        pane_id,
        format!("Moved {count} {}", if count == 1 { "item" } else { "items" }),
        last,
    );
    result.spent_selection = Some(revision);
    result
}

/// An external file manager provides paths only. Snapshot the entire list before moving
/// anything, then recheck each identity immediately before its move.
pub(super) fn paste_external_cut(pane_id: u64, paths: Vec<PathBuf>, dst_dir: &Path, revision: u64) -> MutationResult {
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
    move_cuts(pane_id, &clips, dst_dir, revision)
}

impl MutationJob {
    pub(crate) fn may_clear_clipboard(&self) -> bool {
        matches!(
            self.kind,
            MutationKind::MoveCuts { .. } | MutationKind::ReadClipboard { .. }
        )
    }

    pub(crate) fn run(self) -> MutationResult {
        let pane_id = self.pane_id;
        match self.kind {
            MutationKind::MoveCuts {
                clips,
                revision,
                dst_dir,
            } => {
                if clips.iter().any(|clip| clip.identity.is_none()) {
                    return MutationResult::err(pane_id, crate::transfer::MISSING_IDENTITY.into());
                }
                move_cuts(pane_id, &clips, &dst_dir, revision)
            }
            MutationKind::ReadClipboard {
                offer,
                revision,
                dst_dir,
            } => match offer.read() {
                Ok(crate::transfer::Transfer::Copy(sources)) => copy_paths(pane_id, &sources, &dst_dir),
                Ok(crate::transfer::Transfer::ExternalCut(paths)) => {
                    paste_external_cut(pane_id, paths, &dst_dir, revision)
                }
                Ok(crate::transfer::Transfer::Cut(clips)) => move_cuts(pane_id, &clips, &dst_dir, revision),
                Err(error) => MutationResult::err(pane_id, error),
            },
            MutationKind::CopyPaths { sources, dst_dir } => copy_paths(pane_id, &sources, &dst_dir),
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
