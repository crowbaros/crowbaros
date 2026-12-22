// SPDX-License-Identifier: MIT

mod store;
#[cfg(test)]
mod tests;

use crate::ActionError;
use crate::apps::{self, DesktopEntry, FolderApps};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppCategory {
    Browser,
    Terminal,
    FileManager,
    TextEditor,
    Viewer,
    MediaPlayer,
}

impl AppCategory {
    pub const ALL: [Self; 6] = [
        Self::Browser,
        Self::Terminal,
        Self::FileManager,
        Self::TextEditor,
        Self::Viewer,
        Self::MediaPlayer,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Web Browser",
            Self::Terminal => "Terminal",
            Self::FileManager => "File Manager",
            Self::TextEditor => "Text Editor",
            Self::Viewer => "Image & PDF Viewer",
            Self::MediaPlayer => "Media Player",
        }
    }

    pub fn mimes(self) -> &'static [&'static str] {
        match self {
            Self::Browser => &[
                "x-scheme-handler/http",
                "x-scheme-handler/https",
                "text/html",
                "application/xhtml+xml",
            ],
            Self::Terminal => &[apps::TERMINAL_HANDLER],
            Self::FileManager => &["inode/directory"],
            Self::TextEditor => &["text/plain", "text/markdown"],
            Self::Viewer => &["image/png", "image/jpeg", "image/webp", "application/pdf"],
            Self::MediaPlayer => &[
                "video/mp4",
                "video/x-matroska",
                "video/webm",
                "audio/mpeg",
                "audio/flac",
                "audio/ogg",
                "audio/wav",
            ],
        }
    }

    fn accepts(self, app: &DesktopEntry) -> bool {
        let category = match self {
            Self::Browser => "WebBrowser",
            Self::Terminal => "TerminalEmulator",
            Self::FileManager => "FileManager",
            Self::TextEditor => "TextEditor",
            Self::Viewer => "Viewer",
            Self::MediaPlayer => "AudioVideo",
        };
        app.categories.iter().any(|name| name == category)
            || app.mime_types.iter().any(|mime| self.mimes().contains(&mime.as_str()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultAppsGetArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultAppsSetArgs {
    pub category: AppCategory,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCandidate {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryState {
    pub category: AppCategory,
    pub current: Option<String>,
    /// The name of the current app when it is installed and not among the candidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_name: Option<String>,
    pub varies_by_type: bool,
    pub candidates: Vec<AppCandidate>,
}

impl CategoryState {
    pub fn selected(&self, app: &AppCandidate) -> bool {
        !self.varies_by_type && self.current.as_ref() == Some(&app.id)
    }

    pub fn has_alternatives(&self) -> bool {
        self.candidates.iter().any(|app| !self.selected(app))
    }

    pub fn current_label(&self) -> String {
        if self.candidates.is_empty() && (self.current.is_none() || self.varies_by_type) {
            "No apps available".into()
        } else if self.varies_by_type {
            "Varies by type".into()
        } else if let Some(app) = self.candidates.iter().find(|app| self.selected(app)) {
            app.name.clone()
        } else if let (Some(id), Some(name)) = (&self.current, &self.current_name) {
            let shared = |app: &AppCandidate| app.name.to_lowercase() == name.to_lowercase();
            if RESERVED_NAMES.contains(&name.as_str()) || self.candidates.iter().any(shared) {
                format!("{name} ({id})")
            } else {
                name.clone()
            }
        } else if let Some(id) = &self.current {
            format!("{} (unavailable)", id.trim_end_matches(".desktop"))
        } else {
            "Not set".into()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultApps {
    pub categories: Vec<CategoryState>,
}

const RESERVED_NAMES: [&str; 3] = ["Not set", "No apps available", "Varies by type"];

fn valid_id(id: &str) -> bool {
    id.ends_with(".desktop")
        && !id.starts_with('.')
        && id.trim() == id
        && !id.contains([';', '/'])
        && !id.chars().any(char::is_control)
}

fn catalog(paths: &FolderApps) -> apps::Catalog {
    paths.catalog(&std::env::var_os("PATH").unwrap_or_default(), &apps::current_locale())
}

fn installed_name(paths: &FolderApps, catalog: &apps::Catalog, id: &str) -> Option<String> {
    if let Some(app) = catalog.entries.iter().find(|app| app.id == id) {
        return Some(app.name.clone());
    }
    if !valid_id(id) {
        return None;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    paths.installed(id, &path, &apps::current_locale()).map(|app| app.name)
}

fn choices(category: AppCategory, installed: &[DesktopEntry]) -> Vec<AppCandidate> {
    let mut choices: Vec<_> = installed
        .iter()
        .filter(|app| valid_id(&app.id) && category.accepts(app))
        .map(|app| AppCandidate {
            id: app.id.clone(),
            name: app.name.clone(),
        })
        .collect();
    for group in choices.chunk_by_mut(|a, b| a.name.to_lowercase() == b.name.to_lowercase()) {
        let ambiguous = group.len() > 1;
        for app in group {
            if ambiguous || RESERVED_NAMES.contains(&app.name.as_str()) {
                app.name = format!("{} ({})", app.name, app.id);
            }
        }
    }
    choices
}

fn snapshot(paths: &FolderApps, catalog: &apps::Catalog, personal: &str, defaults: &str) -> DefaultApps {
    let mut names = BTreeMap::new();
    let categories = AppCategory::ALL
        .into_iter()
        .map(|category| {
            let candidates = choices(category, &catalog.entries);
            let mut handlers = category.mimes().iter().map(|mime| {
                if category == AppCategory::Terminal
                    && let Some(terminal) = catalog.terminal(Some(personal), Some(defaults))
                {
                    return Some((terminal.id.clone(), Some(terminal.name.clone())));
                }
                let listed: Vec<_> = [personal, defaults]
                    .into_iter()
                    .flat_map(|list| apps::default_apps_for(list, mime))
                    .collect();
                listed
                    .iter()
                    .filter(|_| category != AppCategory::Terminal)
                    .find_map(|id| {
                        let name = names.entry(*id).or_insert_with(|| installed_name(paths, catalog, id));
                        name.clone().map(|name| ((*id).to_owned(), Some(name)))
                    })
                    .or_else(|| listed.first().map(|id| ((*id).to_owned(), None)))
            });
            let first = handlers.next().flatten();
            let varies_by_type = handlers.any(|id| id != first);
            let (current, name) = first.filter(|_| !varies_by_type).unzip();
            let current_name = name
                .flatten()
                .filter(|_| !candidates.iter().any(|app| Some(&app.id) == current.as_ref()));
            CategoryState {
                category,
                current,
                current_name,
                varies_by_type,
                candidates,
            }
        })
        .collect();
    DefaultApps { categories }
}

/// Read the six default app choices and the installed apps eligible for each.
pub fn get(paths: &FolderApps) -> Result<DefaultApps, ActionError> {
    let personal = store::personal(paths)?;
    let defaults = store::system(paths)?;
    Ok(snapshot(paths, &catalog(paths), &personal, &defaults))
}

/// Check the desktop entry again and save every type in one category together.
pub fn set(paths: &FolderApps, args: &DefaultAppsSetArgs) -> Result<DefaultApps, ActionError> {
    if !valid_id(&args.id) {
        return Err(ActionError::invalid_input(
            "Choose a desktop entry ID from default-apps get.",
        ));
    }
    let catalog = catalog(paths);
    let app = catalog
        .entries
        .iter()
        .find(|entry| entry.id == args.id)
        .ok_or_else(|| {
            ActionError::unavailable(format!(
                "{} is not installed or is unavailable. Refresh the list and choose another app.",
                args.id
            ))
        })?;
    if !args.category.accepts(app) {
        return Err(ActionError::invalid_input(format!(
            "{} cannot handle {}. Choose another app.",
            args.id,
            args.category.label()
        )));
    }
    let defaults = store::system(paths)?;
    let personal = store::save(paths, args)?;
    Ok(snapshot(paths, &catalog, &personal, &defaults))
}
