// SPDX-License-Identifier: MIT
use super::types::AgentEffect;
use crate::agent::state::AgentState;
use crate::agent::types::{DirEntry, DirListing};

/// State of the inline "Make this a project" form inside the drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProjectFormState {
    pub(crate) making: bool,
    pub(crate) name: String,
    pub(crate) folder: String,
    /// Parent place (`~/Projects`, `~/Code`, `~`, etc.) while the folder field
    /// tracks `<place>/<name>`; `None` once the person edits Folder directly or
    /// chooses an exact folder.
    pub(crate) place: Option<String>,
    pub(crate) browse_open: bool,
    pub(crate) browse_loading: bool,
    pub(crate) browse_dir: Option<String>,
    pub(crate) browse_parent: Option<String>,
    pub(crate) browse_home: Option<String>,
    pub(crate) browse_entries: Vec<DirEntry>,
    pub(crate) error: Option<String>,
}

impl Default for ProjectFormState {
    fn default() -> Self {
        Self {
            making: false,
            name: String::new(),
            folder: String::new(),
            place: Some("~/Projects".into()),
            browse_open: false,
            browse_loading: false,
            browse_dir: None,
            browse_parent: None,
            browse_home: None,
            browse_entries: Vec::new(),
            error: None,
        }
    }
}

impl ProjectFormState {
    pub(crate) fn close(&mut self) -> bool {
        let was_open = self.making || self.browse_open || self.browse_loading;
        self.making = false;
        self.browse_open = false;
        self.browse_loading = false;
        self.browse_dir = None;
        self.browse_parent = None;
        self.browse_entries.clear();
        self.error = None;
        was_open
    }

    pub(super) fn name_changed(&mut self, state: &mut AgentState, name: String, effects: &mut Vec<AgentEffect>) {
        let changed = name != self.name;
        self.name.clone_from(&name);
        if changed {
            self.error = None;
            state.clear_error();
        }
        if let Some(place) = self.place.clone() {
            let offered = join_project_place(&place, &name);
            if self.folder != offered {
                self.folder.clone_from(&offered);
                effects.push(AgentEffect::SetProjectFolderText(offered));
            }
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn folder_changed(&mut self, state: &mut AgentState, folder: String, effects: &mut Vec<AgentEffect>) {
        let changed = folder != self.folder;
        self.folder.clone_from(&folder);
        if changed {
            self.error = None;
            state.clear_error();
        }
        if let Some(place) = self.place.as_deref() {
            let offered = join_project_place(place, &self.name);
            if folder != offered {
                self.place = None;
            }
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn on_dirs_listed(&mut self, listing: DirListing) -> bool {
        self.browse_loading = false;
        self.browse_home = Some(listing.home);
        if self.making && self.browse_open {
            self.browse_dir = Some(listing.path);
            self.browse_parent = listing.parent;
            self.browse_entries = listing.entries;
            self.error = None;
            true
        } else {
            false
        }
    }

    pub(super) fn on_agent_error(&mut self) -> bool {
        if self.browse_loading {
            self.browse_loading = false;
            if self.browse_dir.is_none() {
                self.browse_open = false;
            }
            true
        } else {
            false
        }
    }
}

/// Joins a base place (`~/Projects`, `~/Code`, `/home/crowbar`, etc.) with a project name when given.
pub(crate) fn join_project_place(place: &str, name: &str) -> String {
    let base = place.trim_start().trim_end_matches('/');
    let base = if base.trim().is_empty() { "/" } else { base };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else if base == "/" {
        format!("/{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Normalizes a folder input for `list-dirs` browsing while preserving trailing spaces.
pub(crate) fn browse_start_path(folder: &str) -> Option<String> {
    (!folder.trim().is_empty()).then(|| folder.trim_start().to_string())
}

/// Validated `(name, place, path)` arguments for Lever's `make-project` command.
pub(crate) type ProjectFormResult = Result<(Option<String>, Option<String>, Option<String>), String>;

/// Validates the inline "Make this a project" form and returns `(name, place, path)` for Lever.
pub(crate) fn validate_project_form(name: &str, folder: &str, place: Option<&str>) -> ProjectFormResult {
    let name = name.trim();
    if let Some(place) = place {
        if name.is_empty() {
            return Err("Enter a project name.".into());
        }
        if name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.chars().any(char::is_control)
        {
            return Err("Project name must be a single folder name.".into());
        }
        let place_arg = (place != "~/Projects").then(|| place.to_string());
        return Ok((Some(name.to_string()), place_arg, None));
    }
    let folder = folder.trim_start();
    if folder.trim().is_empty() {
        return Err("Enter or choose a folder.".into());
    }
    if folder.chars().any(char::is_control) {
        return Err("Folder path contains an invalid character.".into());
    }
    if !folder.starts_with('/') && folder.trim() != "~" && !folder.starts_with("~/") {
        return Err("Enter an absolute folder path or start with ~/.".into());
    }
    Ok((None, None, Some(folder.to_string())))
}

/// Formats an absolute path using `~` only when Lever has supplied the person's
/// actual home directory.
pub(crate) fn display_folder_path(path: &str, known_home: Option<&str>) -> String {
    if let Some(home) = known_home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
        if path == home {
            return "~".into();
        }
        if let Some(rest) = path.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}
