// SPDX-License-Identifier: MIT
//! Pure navigation state, view modes, pane history, clipboard, overlays, and persisted preferences.
//!
//! `Pane` performs no synchronous filesystem I/O: navigation transitions advance `load_generation`
//! and return a load token for a background worker, and `apply_load` discards stale completions.

use crate::fs_model::{self, Entry, SortField, SortOrder};
use crowbar_actions::open_with::FileApps;
use gpui::{Bounds, Pixels, Point};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ViewMode {
    Columns,
    #[default]
    List,
    Grid,
}

impl ViewMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Columns => "Columns",
            Self::List => "List",
            Self::Grid => "Grid",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    Directory(PathBuf),
    Recents,
    Trash,
    Search { root: PathBuf, query: String },
}

impl Location {
    pub(crate) fn directory(&self) -> Option<&Path> {
        match self {
            Self::Directory(p) => Some(p.as_path()),
            Self::Search { root, .. } => Some(root.as_path()),
            Self::Recents | Self::Trash => None,
        }
    }

    pub(crate) fn is_trash(&self) -> bool {
        matches!(self, Self::Trash)
    }

    pub(crate) fn name(&self, home: &Path) -> String {
        match self {
            Self::Directory(p) => fs_model::folder_name(p, home),
            Self::Recents | Self::Trash | Self::Search { .. } => self.title(home),
        }
    }

    pub(crate) fn title(&self, home: &Path) -> String {
        match self {
            Self::Directory(p) => fs_model::display_path(p, home),
            Self::Recents => "Recents".into(),
            Self::Trash => "Trash".into(),
            Self::Search { query, .. } => format!("Search: {query}"),
        }
    }
}

/// Display/sort options shared by directory listings, Miller columns, and search jobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ListingOptions {
    pub(crate) show_hidden: bool,
    pub(crate) sort_field: SortField,
    pub(crate) sort_order: SortOrder,
}

/// Read the entries for `location` on a background worker thread, stopping early if `cancel` is set.
pub(crate) fn load_location_cancellable(
    location: &Location,
    home: &Path,
    opts: ListingOptions,
    cancel: &AtomicBool,
) -> Result<Vec<Entry>, String> {
    match location {
        Location::Directory(dir) => {
            fs_model::read_directory_cancellable(dir, opts.show_hidden, opts.sort_field, opts.sort_order, cancel)
        }
        Location::Recents => Ok(fs_model::read_recents_cancellable(home, 100, cancel)),
        Location::Trash => Ok(fs_model::read_trash()),
        Location::Search { root, query } => Ok(fs_model::search_below_cancellable(
            root,
            query,
            opts.show_hidden,
            200,
            cancel,
        )),
    }
}

/// Read the entries for `location` on a background worker thread.
#[cfg(test)]
pub(crate) fn load_location(location: &Location, home: &Path, opts: ListingOptions) -> Result<Vec<Entry>, String> {
    load_location_cancellable(location, home, opts, &AtomicBool::new(false))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardOp {
    Copy,
    Cut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileClipboard {
    pub(crate) op: ClipboardOp,
    pub(crate) path: PathBuf,
    /// The device and inode of what was cut or copied. A cut's paste checks it (see
    /// [`FileClipboard::may_paste`]).
    pub(crate) identity: Option<(u64, u64)>,
}

impl FileClipboard {
    /// Whether a paste may go ahead, given the device and inode now at the path. A cut moves the
    /// item itself, so it must still be that item. A copy takes the path's contents as they are
    /// now: an editor's save gives the file a new inode without making it something else.
    pub(crate) fn may_paste(&self, now: Option<(u64, u64)>) -> bool {
        self.op == ClipboardOp::Copy || now == self.identity
    }
}

pub(crate) struct FileSelection {
    items: Arc<[FileClipboard]>,
    dismissed: Cell<bool>,
}

impl FileSelection {
    pub(crate) fn new(items: Vec<FileClipboard>) -> Self {
        Self {
            items: items.into(),
            dismissed: Cell::new(false),
        }
    }

    pub(crate) fn items(&self) -> &Arc<[FileClipboard]> {
        &self.items
    }

    pub(crate) fn is_cut(&self) -> bool {
        self.items.first().is_some_and(|item| item.op == ClipboardOp::Cut)
    }

    pub(crate) fn visible(&self) -> &[FileClipboard] {
        if self.dismissed.get() { &[] } else { &self.items }
    }

    pub(crate) fn dismiss(&self) {
        self.dismissed.set(true);
    }

    pub(crate) fn can_paste(&self) -> bool {
        self.items
            .first()
            .is_some_and(|item| item.op == ClipboardOp::Copy || !self.dismissed.get())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PromptMode {
    Path,
    Search,
    Rename(PathBuf),
    NewFolder(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuickPreviewContent {
    Loading,
    Ready(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuAnchor {
    Pointer(Point<Pixels>),
    Beside(Bounds<Pixels>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FolderChoices {
    View,
    Sort,
}

impl FolderChoices {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::View => "View",
            Self::Sort => "Sort",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FolderMenu {
    pub(crate) anchor: MenuAnchor,
    pub(crate) in_folder: bool,
    pub(crate) can_paste: bool,
    pub(crate) choices: Option<FolderChoices>,
}

#[derive(Clone, Debug)]
pub(crate) enum Overlay {
    QuickPreview(Entry, QuickPreviewContent),
    Help,
    ViewMenu,
    SortMenu,
    ContextMenu(Entry, MenuAnchor),
    FolderMenu(FolderMenu),
    ConfirmDelete(Entry),
    Compress(Vec<PathBuf>),
    OpenWith(OpenWith),
}

#[derive(Clone, Debug)]
pub(crate) struct OpenWith {
    pub(crate) entry: Entry,
    pub(crate) anchor: MenuAnchor,
    pub(crate) files: Vec<String>,
    pub(crate) subject: String,
    pub(crate) lookup: u64,
    pub(crate) apps: OpenWithApps,
    pub(crate) others: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum OpenWithApps {
    Finding,
    Found(FileApps),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingSelect {
    /// Select this exact path once the load finishes (e.g. parent folder on `go_up`, or newly created item).
    Explicit(PathBuf),
    /// Preserve whatever entry is currently selected when the reload finishes, including any
    /// selection changes the person made while the reload was running.
    KeepCurrent,
}

#[derive(Clone, Debug)]
pub(crate) struct Pane {
    pub(crate) id: u64,
    pub(crate) location: Location,
    pub(crate) entries: Vec<Entry>,
    pub(crate) selected: Option<usize>,
    pub(crate) select_first_on_load: bool,
    marked: HashSet<PathBuf>,
    anchor: Option<usize>,
    pub(crate) back: Vec<Location>,
    pub(crate) forward: Vec<Location>,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) load_generation: u64,
    pending_select: Option<PendingSelect>,
}

impl Pane {
    /// Create a pane positioned at `initial` with no synchronous disk I/O. Call
    /// [`Self::begin_reload`] to obtain the first load generation for a background worker.
    pub(crate) fn new(id: u64, initial: PathBuf) -> Self {
        Self {
            id,
            location: Location::Directory(initial),
            entries: Vec::new(),
            selected: None,
            select_first_on_load: true,
            marked: HashSet::new(),
            anchor: None,
            back: Vec::new(),
            forward: Vec::new(),
            error: None,
            loading: false,
            load_generation: 0,
            pending_select: None,
        }
    }

    pub(crate) fn shows_folder(&self) -> bool {
        matches!(self.location, Location::Directory(_))
            && self.error.is_none()
            && !(self.loading && self.entries.is_empty())
    }

    pub(crate) fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|i| self.entries.get(i))
    }

    pub(crate) fn single_selection(&self) -> Option<&Entry> {
        let entry = self.selected_entry()?;
        (self.marked.is_empty() || (self.marked.len() == 1 && self.marked.contains(&entry.path))).then_some(entry)
    }

    pub(crate) fn selected_entries(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(idx, _)| self.is_selected(*idx))
            .map(|(_, entry)| entry)
            .collect()
    }

    pub(crate) fn selection_or<'a>(&'a self, entry: &'a Entry) -> Vec<&'a Entry> {
        let selected = self.selected_entries();
        if selected.iter().any(|other| other.path == entry.path) {
            selected
        } else {
            vec![entry]
        }
    }

    pub(crate) fn is_selected(&self, idx: usize) -> bool {
        self.selected == Some(idx) || self.entries.get(idx).is_some_and(|e| self.marked.contains(&e.path))
    }

    pub(crate) fn select(&mut self, idx: usize, toggle: bool, range: bool) {
        if idx >= self.entries.len() {
            return;
        }
        if range {
            let anchor = *self.anchor.get_or_insert(self.selected.unwrap_or(idx));
            self.marked = self.entries[idx.min(anchor)..=idx.max(anchor)]
                .iter()
                .map(|e| e.path.clone())
                .collect();
        } else if toggle {
            self.anchor = Some(idx);
            if let Some(active) = self.selected_entry().map(|e| e.path.clone()) {
                self.marked.insert(active);
            }
            let path = self.entries[idx].path.clone();
            if !self.marked.insert(path.clone()) {
                self.marked.remove(&path);
                self.selected = self.entries.iter().position(|e| self.marked.contains(&e.path));
                return;
            }
        } else {
            self.marked.clear();
            self.anchor = Some(idx);
        }
        self.selected = Some(idx);
    }

    pub(crate) fn select_all_matching(&mut self, accepts: impl Fn(&Entry) -> bool) {
        if self.loading || self.error.is_some() || self.location.is_trash() {
            return;
        }
        self.marked = self
            .entries
            .iter()
            .filter(|e| accepts(e))
            .map(|e| e.path.clone())
            .collect();
        self.selected = self
            .selected
            .filter(|&i| self.entries.get(i).is_some_and(|e| self.marked.contains(&e.path)))
            .or_else(|| self.entries.iter().position(|e| self.marked.contains(&e.path)));
        self.anchor = self.selected;
    }

    pub(crate) fn extend_selection(&mut self, delta: isize) {
        if !self.entries.is_empty() {
            let next = self
                .selected
                .unwrap_or(0)
                .saturating_add_signed(delta)
                .min(self.entries.len() - 1);
            self.select(next, false, true);
        }
    }

    /// Navigate to `target` without performing disk I/O, returning the new load generation.
    pub(crate) fn navigate(&mut self, target: Location, select_path: Option<PathBuf>) -> u64 {
        let changed = self.location != target;
        if changed {
            self.back.push(self.location.clone());
            if self.back.len() > 64 {
                self.back.remove(0);
            }
            self.forward.clear();
            self.location = target;
            self.entries.clear();
            self.marked.clear();
            self.anchor = None;
            self.selected = None;
        }
        self.begin_load(select_path, !changed)
    }

    pub(crate) fn go_back(&mut self) -> Option<u64> {
        let prev = self.back.pop()?;
        let current = std::mem::replace(&mut self.location, prev);
        self.forward.push(current);
        self.entries.clear();
        self.marked.clear();
        self.anchor = None;
        self.selected = None;
        Some(self.begin_load(None, false))
    }

    pub(crate) fn go_forward(&mut self) -> Option<u64> {
        let next = self.forward.pop()?;
        let current = std::mem::replace(&mut self.location, next);
        self.back.push(current);
        self.entries.clear();
        self.marked.clear();
        self.anchor = None;
        self.selected = None;
        Some(self.begin_load(None, false))
    }

    pub(crate) fn go_up(&mut self) -> Option<u64> {
        let current_dir = match &self.location {
            Location::Directory(p) => p.clone(),
            Location::Search { root, .. } => {
                let r = root.clone();
                return Some(self.navigate(Location::Directory(r), None));
            }
            Location::Recents | Location::Trash => return None,
        };
        let parent = current_dir.parent().map(Path::to_path_buf)?;
        if parent == current_dir {
            return None;
        }
        Some(self.navigate(Location::Directory(parent), Some(current_dir)))
    }

    /// Start an in-place reload of the current location, keeping existing entries visible until
    /// the background read completes.
    pub(crate) fn begin_reload(&mut self, prefer_select: Option<PathBuf>) -> u64 {
        self.begin_load(prefer_select, true)
    }

    fn begin_load(&mut self, prefer_select: Option<PathBuf>, keep_selection_fallback: bool) -> u64 {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.loading = true;
        self.error = None;
        self.pending_select = match prefer_select {
            Some(path) => {
                self.marked.clear();
                self.anchor = None;
                Some(PendingSelect::Explicit(path))
            }
            None if keep_selection_fallback => {
                if matches!(self.pending_select, Some(PendingSelect::Explicit(_))) {
                    self.pending_select.take()
                } else {
                    Some(PendingSelect::KeepCurrent)
                }
            }
            None => None,
        };
        self.load_generation
    }

    /// Apply a completed background load if `generation` matches the pane's current load.
    /// Returns `false` when the result is stale and discarded.
    pub(crate) fn apply_load(&mut self, generation: u64, result: Result<Vec<Entry>, String>) -> bool {
        if generation != self.load_generation {
            return false;
        }
        self.loading = false;
        let prefer = match self.pending_select.take() {
            Some(PendingSelect::Explicit(path)) => Some(path),
            Some(PendingSelect::KeepCurrent) => self.selected_entry().map(|e| e.path.clone()),
            None => None,
        };
        match result {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.marked.clear();
                self.anchor = None;
                self.error = Some(e);
            }
        }
        self.selected = prefer
            .and_then(|prev| self.entries.iter().position(|e| e.path == prev))
            .or((self.select_first_on_load && !self.entries.is_empty()).then_some(0));
        self.anchor = None;
        if !self.marked.is_empty() {
            let listed: HashSet<_> = self.entries.iter().map(|e| &e.path).collect();
            self.marked.retain(|p| listed.contains(p));
        }
        true
    }

    pub(crate) fn move_selection(&mut self, delta: isize) {
        if self.entries.is_empty() {
            self.selected = None;
            return;
        }
        let len = self.entries.len() as isize;
        let next = self
            .selected
            .map_or(0, |i| (i as isize + delta).clamp(0, len - 1) as usize);
        self.select(next, false, false);
    }

    pub(crate) fn select_first(&mut self) {
        self.select(0, false, false);
    }

    pub(crate) fn select_last(&mut self) {
        self.select(self.entries.len().saturating_sub(1), false, false);
    }
}

/// Persistent user state for Files (pinned folders, view mode, inspector visibility).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedState {
    #[serde(default = "default_schema")]
    pub(crate) schema_version: u32,
    #[serde(default)]
    pub(crate) view_mode: ViewMode,
    #[serde(default = "default_true")]
    pub(crate) show_inspector: bool,
    #[serde(default)]
    pub(crate) show_hidden: bool,
    #[serde(default)]
    pub(crate) pinned: Vec<PathBuf>,
    /// Set when an existing state file could not be loaded (e.g. exceeded `MAX_STATE_BYTES`),
    /// preventing subsequent saves from overwriting the user's file on disk with defaults.
    #[serde(skip)]
    pub(crate) persist_blocked: bool,
}

fn default_schema() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

const MAX_STATE_BYTES: u64 = 256 * 1024;

impl SavedState {
    fn defaults(persist_blocked: bool) -> Self {
        Self {
            schema_version: 1,
            show_inspector: true,
            persist_blocked,
            ..Default::default()
        }
    }

    pub(crate) fn config_path() -> Option<PathBuf> {
        crowbar_fs::crowbar_config_path("files.json").ok()
    }

    pub(crate) fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::defaults(false);
        };
        Self::load_from(&path)
    }

    pub(crate) fn load_from(path: &Path) -> Self {
        match crowbar_fs::read_regular_bounded(path, MAX_STATE_BYTES) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| Self::defaults(false)),
            Err(crowbar_fs::ReadError::NotFound(_)) => Self::defaults(false),
            Err(
                crowbar_fs::ReadError::TooLarge { .. }
                | crowbar_fs::ReadError::NotRegularFile
                | crowbar_fs::ReadError::PermissionDenied(_)
                | crowbar_fs::ReadError::Io(_),
            ) => Self::defaults(true),
        }
    }

    pub(crate) fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Err("Cannot determine configuration directory for Files preferences.".into());
        };
        self.save_to(&path)
    }

    pub(crate) fn save_to(&self, path: &Path) -> Result<(), String> {
        if self.persist_blocked {
            return Err("Saved preferences could not be loaded; existing file left unchanged.".into());
        }
        let mut json = serde_json::to_vec_pretty(self).map_err(|e| format!("Could not serialize preferences: {e}"))?;
        json.push(b'\n');
        if json.len() as u64 > MAX_STATE_BYTES {
            return Err("Preferences exceed the 256 KiB limit; changes were not saved.".into());
        }
        crowbar_fs::write_private_atomic(path, &json).map_err(|e| format!("Could not save preferences: {e}"))
    }

    pub(crate) fn try_toggle_pin(&mut self, dir: &Path) -> Result<bool, String> {
        if self.persist_blocked {
            return Err("Saved preferences could not be loaded; existing file left unchanged.".into());
        }
        if let Some(pos) = self.pinned.iter().position(|p| p == dir) {
            self.pinned.remove(pos);
            return Ok(false);
        }
        self.pinned.push(dir.to_path_buf());
        let fits =
            serde_json::to_vec_pretty(self).is_ok_and(|json| (json.len() as u64).saturating_add(1) <= MAX_STATE_BYTES);
        if !fits {
            self.pinned.pop();
            return Err("Too many pinned folders to save preferences (256 KiB limit).".into());
        }
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn toggle_pin(&mut self, dir: &Path) -> bool {
        self.try_toggle_pin(dir).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_cut_pastes_only_the_item_it_cut_and_a_copy_pastes_the_path_as_it_is() {
        let taken = |op| FileClipboard {
            op,
            path: PathBuf::from("/home/alex/Report"),
            identity: Some((1, 100)),
        };
        assert!(taken(ClipboardOp::Cut).may_paste(Some((1, 100))));
        assert!(!taken(ClipboardOp::Cut).may_paste(Some((1, 200))));
        assert!(!taken(ClipboardOp::Cut).may_paste(None));
        assert!(taken(ClipboardOp::Copy).may_paste(Some((1, 200))));
    }

    fn temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("crowbaros-files-state-{}-{id}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn complete_load(pane: &mut Pane, generation: u64, home: &Path) {
        let res = load_location(&pane.location, home, ListingOptions::default());
        assert!(pane.apply_load(generation, res));
    }

    #[test]
    fn pane_navigation_back_forward_up_and_stale_load_rejection() {
        let root = temp_dir("nav");
        let child = root.join("sub");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("a.txt"), "a").unwrap();

        let mut pane = Pane::new(1, root.clone());
        let g1 = pane.begin_reload(None);
        assert!(pane.loading);
        complete_load(&mut pane, g1, &root);
        assert!(!pane.loading);
        assert_eq!(pane.entries.len(), 1);
        assert_eq!(pane.selected, Some(0));

        let g2 = pane.navigate(Location::Directory(child.clone()), None);
        assert!(!pane.apply_load(g1, Ok(Vec::new())));
        assert!(pane.loading);
        complete_load(&mut pane, g2, &root);
        assert_eq!(pane.location, Location::Directory(child.clone()));
        assert_eq!(pane.entries.len(), 1);
        assert_eq!(pane.entries[0].name, "a.txt");

        let g3 = pane.go_back().unwrap();
        complete_load(&mut pane, g3, &root);
        assert_eq!(pane.location, Location::Directory(root.clone()));

        let g4 = pane.go_forward().unwrap();
        complete_load(&mut pane, g4, &root);
        assert_eq!(pane.location, Location::Directory(child.clone()));

        let g5 = pane.go_up().unwrap();
        complete_load(&mut pane, g5, &root);
        assert_eq!(pane.location, Location::Directory(root.clone()));
        assert_eq!(pane.selected_entry().map(|e| e.path.as_path()), Some(child.as_path()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reload_preserves_selection_changes_made_while_loading_and_pending_go_up_target() {
        let root = temp_dir("reload-sel");
        let child = root.join("sub");
        fs::create_dir(&child).unwrap();
        fs::write(root.join("alpha.txt"), "a").unwrap();
        fs::write(root.join("beta.txt"), "b").unwrap();

        let mut pane = Pane::new(1, root.clone());
        let g1 = pane.begin_reload(None);
        complete_load(&mut pane, g1, &root);
        let alpha_idx = pane.entries.iter().position(|e| e.name == "alpha.txt").unwrap();
        let beta_idx = pane.entries.iter().position(|e| e.name == "beta.txt").unwrap();
        pane.selected = Some(alpha_idx);

        let g_reload = pane.begin_reload(None);
        pane.selected = Some(beta_idx);
        complete_load(&mut pane, g_reload, &root);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt"),
            "selection changed while reloading must not snap back to the older selection"
        );

        let g_sub = pane.navigate(Location::Directory(child.clone()), None);
        complete_load(&mut pane, g_sub, &root);
        let _g_up = pane.go_up().unwrap();
        assert!(pane.entries.is_empty());
        let g_reup = pane.begin_reload(None);
        complete_load(&mut pane, g_reup, &root);
        assert_eq!(
            pane.selected_entry().map(|e| e.path.as_path()),
            Some(child.as_path()),
            "begin_reload while navigating up must preserve the explicit pending selection"
        );

        let _g_exp = pane.begin_reload(Some(root.join("beta.txt")));
        let g_exp_refresh = pane.begin_reload(None);
        complete_load(&mut pane, g_exp_refresh, &root);
        assert_eq!(
            pane.selected_entry().map(|e| e.name.as_str()),
            Some("beta.txt"),
            "explicit pending selection must survive an intervening refresh"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn view_mode_labels_and_pins_toggle() {
        assert_eq!(ViewMode::List.label(), "List");
        assert_eq!(ViewMode::Columns.label(), "Columns");
        assert_eq!(ViewMode::Grid.label(), "Grid");

        let mut saved = SavedState::default();
        let p = PathBuf::from("/tmp/demo");
        assert!(saved.toggle_pin(&p));
        assert_eq!(saved.pinned, vec![p.clone()]);
        assert!(!saved.toggle_pin(&p));
        assert!(saved.pinned.is_empty());
    }

    #[test]
    fn saved_state_uses_isolated_staging_files_for_concurrent_saves() {
        let root = temp_dir("save-staging");
        let cfg = root.join("files.json");
        let legacy_tmp = root.join("files.json.tmp");
        fs::write(&legacy_tmp, "sentinel").unwrap();

        let workers: Vec<_> = (0..4)
            .map(|i| {
                let cfg = cfg.clone();
                std::thread::spawn(move || {
                    for step in 0..8 {
                        let state = SavedState {
                            schema_version: 1,
                            view_mode: if (i + step) % 2 == 0 {
                                ViewMode::Grid
                            } else {
                                ViewMode::List
                            },
                            show_inspector: step % 2 == 0,
                            show_hidden: i % 2 == 0,
                            pinned: vec![PathBuf::from(format!("/home/crowbar/p-{i}-{step}"))],
                            ..Default::default()
                        };
                        let _ = state.save_to(&cfg);
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }

        assert_eq!(
            fs::read_to_string(&legacy_tmp).unwrap(),
            "sentinel",
            "save must use unique staging paths instead of shared files.json.tmp"
        );
        let parsed: SavedState = serde_json::from_slice(&fs::read(&cfg).unwrap())
            .expect("concurrent saves must always leave valid JSON on disk");
        assert_eq!(parsed.schema_version, 1);

        let leftover_temps: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name.starts_with("files.json.") && name.ends_with(".tmp") && name != "files.json.tmp")
            .collect();
        assert!(leftover_temps.is_empty(), "staging temp files must be cleaned up");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn oversized_saved_state_is_preserved_on_disk_and_save_enforces_load_limit() {
        let root = temp_dir("oversized-state");
        let cfg = root.join("files.json");

        let mut legacy = SavedState::defaults(false);
        for i in 0..6000 {
            legacy
                .pinned
                .push(PathBuf::from(format!("/home/crowbar/projects/pinned-folder-{i:05}")));
        }
        let legacy_json = serde_json::to_vec_pretty(&legacy).unwrap();
        assert!(legacy_json.len() as u64 > MAX_STATE_BYTES);
        fs::write(&cfg, &legacy_json).unwrap();

        let mut loaded = SavedState::load_from(&cfg);
        assert!(loaded.persist_blocked);
        assert!(loaded.pinned.is_empty());
        loaded.show_hidden = true;
        assert!(
            loaded.save_to(&cfg).is_err(),
            "saving over a blocked oversized state must report an error"
        );
        assert_eq!(
            fs::read(&cfg).unwrap(),
            legacy_json,
            "an oversized existing files.json must remain untouched on disk"
        );

        let cfg2 = root.join("files-bounded.json");
        let baseline = SavedState::defaults(false);
        baseline.save_to(&cfg2).unwrap();
        let before = fs::read(&cfg2).unwrap();
        assert!(legacy.save_to(&cfg2).is_err());
        assert_eq!(
            fs::read(&cfg2).unwrap(),
            before,
            "save_to must not write a state file larger than MAX_STATE_BYTES"
        );

        let before_pins = legacy.pinned.len();
        assert!(
            legacy.try_toggle_pin(Path::new("/home/crowbar/one-too-many")).is_err(),
            "adding a pin past MAX_STATE_BYTES must return an error"
        );
        assert_eq!(legacy.pinned.len(), before_pins, "failed pin addition must roll back");

        let _ = fs::remove_dir_all(&root);
    }
}
