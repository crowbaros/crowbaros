// SPDX-License-Identifier: MIT
//! Default Applications management via `$XDG_CONFIG_HOME/mimeapps.list`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AppCategory {
    Browser,
    Terminal,
    FileManager,
    TextEditor,
    Viewer,
    MediaPlayer,
}

impl AppCategory {
    pub(crate) const ALL: [Self; 6] = [
        Self::Browser,
        Self::Terminal,
        Self::FileManager,
        Self::TextEditor,
        Self::Viewer,
        Self::MediaPlayer,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Browser => "Web Browser",
            Self::Terminal => "Terminal",
            Self::FileManager => "File Manager",
            Self::TextEditor => "Text Editor",
            Self::Viewer => "Image & PDF Viewer",
            Self::MediaPlayer => "Media Player",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Browser => "Opens links and HTML",
            Self::Terminal => {
                "Super+Enter opens this app, or foot if none is set. The Agent reads text in foot. In other terminals it sees pictures."
            }
            Self::FileManager => "Opens folders",
            Self::TextEditor => "Opens text and Markdown",
            Self::Viewer => "Opens images and PDFs",
            Self::MediaPlayer => "Plays audio and video",
        }
    }

    pub(crate) fn mimes(self) -> &'static [&'static str] {
        match self {
            Self::Browser => &[
                "x-scheme-handler/http",
                "x-scheme-handler/https",
                "text/html",
                "application/xhtml+xml",
            ],
            Self::Terminal => &[crowbar_actions::apps::TERMINAL_HANDLER],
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

    pub(crate) fn desktop_category_hint(self) -> &'static str {
        match self {
            Self::Browser => "WebBrowser",
            Self::Terminal => "TerminalEmulator",
            Self::FileManager => "FileManager",
            Self::TextEditor => "TextEditor",
            Self::Viewer => "Viewer",
            Self::MediaPlayer => "AudioVideo",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppCandidate {
    pub(crate) desktop_id: String,
    pub(crate) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CategoryState {
    pub(crate) category: AppCategory,
    pub(crate) current: Option<String>,
    varies_by_type: bool,
    pub(crate) candidates: Vec<AppCandidate>,
}

impl CategoryState {
    pub(crate) fn selected(&self, app: &AppCandidate) -> bool {
        !self.varies_by_type && self.current.as_ref() == Some(&app.desktop_id)
    }

    pub(crate) fn has_alternatives(&self) -> bool {
        self.candidates.iter().any(|app| !self.selected(app))
    }

    pub(crate) fn current_label(&self) -> String {
        if self.candidates.is_empty() && (self.current.is_none() || self.varies_by_type) {
            "No apps available".into()
        } else if self.varies_by_type {
            "Varies by type".into()
        } else if let Some(app) = self.candidates.iter().find(|app| self.selected(app)) {
            app.name.clone()
        } else if let Some(id) = &self.current {
            format!("{} (unavailable)", id.trim_end_matches(".desktop"))
        } else {
            "Not set".into()
        }
    }
}

/// Lossless INI representation of `mimeapps.list` preserving section order and
/// unrelated sections/keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MimeApps {
    sections: Vec<(String, Vec<(String, String)>)>,
}

impl MimeApps {
    pub(crate) fn parse(text: &str) -> Self {
        let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = line[1..line.len() - 1].trim().to_string();
                if !sections.iter().any(|(s, _)| s == &name) {
                    sections.push((name, Vec::new()));
                }
            } else if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_string();
                let val = v.trim().to_string();
                if sections.is_empty() {
                    sections.push(("Default Applications".into(), Vec::new()));
                }
                if let Some((_, entries)) = sections.last_mut() {
                    if let Some(existing) = entries.iter_mut().find(|(ek, _)| ek == &key) {
                        existing.1 = val;
                    } else {
                        entries.push((key, val));
                    }
                }
            }
        }
        Self { sections }
    }

    pub(crate) fn get_default(&self, mime: &str) -> Option<&str> {
        self.sections
            .iter()
            .find(|(s, _)| s == "Default Applications")
            .and_then(|(_, entries)| entries.iter().find(|(k, _)| k == mime))
            .map(|(_, v)| v.split(';').next().unwrap_or(v).trim())
            .filter(|v| !v.is_empty())
    }

    pub(crate) fn set_default(&mut self, mime: &str, desktop_id: &str) {
        if let Some((_, entries)) = self.sections.iter_mut().find(|(s, _)| s == "Default Applications") {
            if let Some(existing) = entries.iter_mut().find(|(k, _)| k == mime) {
                existing.1 = desktop_id.to_string();
            } else {
                entries.push((mime.to_string(), desktop_id.to_string()));
            }
        } else {
            self.sections.insert(
                0,
                (
                    "Default Applications".into(),
                    vec![(mime.to_string(), desktop_id.to_string())],
                ),
            );
        }
    }

    pub(crate) fn serialize(&self) -> String {
        let mut out = String::new();
        for (idx, (section, entries)) in self.sections.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            out.push('[');
            out.push_str(section);
            out.push_str("]\n");
            for (k, v) in entries {
                out.push_str(k);
                out.push('=');
                out.push_str(v);
                out.push('\n');
            }
        }
        out
    }
}

pub(crate) fn user_mimeapps_path() -> Result<PathBuf, String> {
    let base = crowbar_fs::xdg_config_dir().map_err(|_| "Cannot find your configuration directory.".to_string())?;
    Ok(base.join("mimeapps.list"))
}

pub(crate) fn save_mimeapps_atomic(path: &Path, mimeapps: &MimeApps) -> Result<(), String> {
    let content = mimeapps.serialize();
    crowbar_fs::write_atomic(
        path,
        content.as_bytes(),
        crowbar_fs::WriteOptions::private().with_file_mode(0o644),
    )
    .map_err(|e| format!("Could not save mimeapps.list: {e}"))
}

struct DesktopInfo {
    desktop_id: String,
    name: String,
    mimes: Vec<String>,
    categories: Vec<String>,
}

fn parse_desktop_entry(desktop_id: String, text: &str) -> Option<DesktopInfo> {
    let mut in_main = false;
    let mut name = None;
    let mut mimes = Vec::new();
    let mut categories = Vec::new();
    let mut hidden = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "Name" if name.is_none() => name = Some(v.trim().to_string()),
                "MimeType" => {
                    mimes.extend(
                        v.split(';')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                    );
                }
                "Categories" => {
                    categories.extend(
                        v.split(';')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                    );
                }
                "Hidden" | "NoDisplay" if v.trim().eq_ignore_ascii_case("true") => {
                    hidden = true;
                }
                _ => {}
            }
        }
    }
    if hidden {
        return None;
    }
    Some(DesktopInfo {
        name: name
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| desktop_id.trim_end_matches(".desktop").to_string()),
        desktop_id,
        mimes,
        categories,
    })
}

fn scan_desktop_dirs(dirs: &[PathBuf]) -> Vec<DesktopInfo> {
    let mut by_id: BTreeMap<String, DesktopInfo> = BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Some(id) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if by_id.contains_key(&id) {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path)
                && let Some(info) = parse_desktop_entry(id.clone(), &text)
            {
                by_id.insert(id, info);
            }
        }
    }
    by_id.into_values().collect()
}

/// Concrete filesystem paths used by Default Apps discovery and persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DefaultAppsPaths {
    pub(crate) user_mimeapps: Option<PathBuf>,
    pub(crate) system_mimeapps: PathBuf,
    pub(crate) desktop_dirs: Vec<PathBuf>,
}

impl DefaultAppsPaths {
    pub(crate) fn for_user() -> Self {
        let mut desktop_dirs = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            desktop_dirs.push(crowbar_actions::apps::personal_application_dir_in(Path::new(&home)));
        }
        desktop_dirs.push(PathBuf::from("/usr/local/share/applications"));
        desktop_dirs.push(PathBuf::from("/usr/share/applications"));
        Self {
            user_mimeapps: user_mimeapps_path().ok(),
            system_mimeapps: PathBuf::from(crowbar_actions::apps::SYSTEM_MIMEAPPS),
            desktop_dirs,
        }
    }
}

pub(crate) fn load_default_apps_from(paths: &DefaultAppsPaths) -> Vec<CategoryState> {
    let user_mime = paths
        .user_mimeapps
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .map_or_default(|t| MimeApps::parse(&t));
    let system_mime = fs::read_to_string(&paths.system_mimeapps).map_or_default(|t| MimeApps::parse(&t));

    let installed = scan_desktop_dirs(&paths.desktop_dirs);
    build_category_states(&user_mime, &system_mime, &installed)
}

fn build_category_states(
    user_mime: &MimeApps,
    system_mime: &MimeApps,
    installed: &[DesktopInfo],
) -> Vec<CategoryState> {
    AppCategory::ALL
        .into_iter()
        .map(|category| {
            let defaults: Vec<_> = category
                .mimes()
                .iter()
                .map(|mime| user_mime.get_default(mime).or_else(|| system_mime.get_default(mime)))
                .collect();
            let current = defaults[0];
            let varies_by_type = defaults.iter().any(|id| *id != current);

            let mut candidates: Vec<AppCandidate> = installed
                .iter()
                .filter(|d| {
                    defaults.contains(&Some(d.desktop_id.as_str()))
                        || category.mimes().iter().any(|m| d.mimes.iter().any(|dm| dm == m))
                        || d.categories.iter().any(|c| c == category.desktop_category_hint())
                })
                .map(|d| AppCandidate {
                    desktop_id: d.desktop_id.clone(),
                    name: d.name.clone(),
                })
                .collect();

            candidates.sort_by_key(|a| a.name.to_lowercase());
            for group in candidates.chunk_by_mut(|a, b| a.name.to_lowercase() == b.name.to_lowercase()) {
                let ambiguous = group.len() > 1;
                for app in group {
                    if ambiguous || matches!(app.name.as_str(), "Not set" | "No apps available" | "Varies by type") {
                        app.name = format!("{} ({})", app.name, app.desktop_id);
                    }
                }
            }
            CategoryState {
                category,
                current: current.map(str::to_owned),
                varies_by_type,
                candidates,
            }
        })
        .collect()
}

pub(crate) fn set_category_default(category: AppCategory, desktop_id: &str) -> Result<(), String> {
    let path = user_mimeapps_path()?;
    set_category_default_at(&path, category, desktop_id)
}

pub(crate) fn set_category_default_at(path: &Path, category: AppCategory, desktop_id: &str) -> Result<(), String> {
    let mut mimeapps = fs::read_to_string(path).map_or_default(|t| MimeApps::parse(&t));
    for mime in category.mimes() {
        mimeapps.set_default(mime, desktop_id);
    }
    save_mimeapps_atomic(path, &mimeapps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_app_is_a_choice_only_when_installed_even_without_type_hints() {
        let installed = parse_desktop_entry("other.desktop".into(), "[Desktop Entry]\nName=Other").unwrap();
        let user = MimeApps::parse("[Default Applications]\nx-scheme-handler/http=absent.desktop\n");
        let system = MimeApps::parse("[Default Applications]\nx-scheme-handler/http=other.desktop\n");
        let entries = [installed];
        let stale = build_category_states(&user, &system, &entries);
        assert_eq!(stale[0].current.as_deref(), Some("absent.desktop"));
        assert!(stale[0].candidates.is_empty());
        let system = build_category_states(&MimeApps::default(), &system, &entries);
        assert_eq!(system[0].current.as_deref(), Some("other.desktop"));
        assert_eq!(system[0].candidates.len(), 1);
        assert_eq!(system[0].candidates[0].name, "Other");
        assert!(system[1].candidates.is_empty());
    }

    #[test]
    fn matching_names_stay_distinct_across_unicode_case_variants() {
        let apps = [
            ("a.desktop", "Éditeur"),
            ("b.desktop", "éditeur"),
            ("c.desktop", "Éditeur"),
        ]
        .map(|(id, name)| {
            parse_desktop_entry(
                id.into(),
                &format!("[Desktop Entry]\nName={name}\nMimeType=text/plain;\n"),
            )
            .unwrap()
        });
        let states = build_category_states(&MimeApps::default(), &MimeApps::default(), &apps);
        let editor = states.iter().find(|s| s.category == AppCategory::TextEditor).unwrap();
        let labels: Vec<_> = editor.candidates.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(
            labels,
            ["Éditeur (a.desktop)", "éditeur (b.desktop)", "Éditeur (c.desktop)"]
        );
    }

    #[test]
    fn split_file_types_with_no_installed_handler_say_no_apps_are_available() {
        let user = MimeApps::parse("[Default Applications]\ntext/plain=missing.desktop\ntext/markdown=gone.desktop\n");
        let states = build_category_states(&user, &MimeApps::default(), &[]);
        let editor = states.iter().find(|s| s.category == AppCategory::TextEditor).unwrap();
        assert!(!editor.has_alternatives());
        assert_eq!(editor.current_label(), "No apps available");
    }

    #[test]
    fn mimeapps_roundtrip_preserves_unrelated_sections_and_keys() {
        let initial = "\
[Default Applications]
inode/directory=com.crowbaros.Files.desktop
x-scheme-handler/https=chromium.desktop

[Added Associations]
text/plain=foot.desktop
";
        let mut parsed = MimeApps::parse(initial);
        assert_eq!(
            parsed.get_default("inode/directory"),
            Some("com.crowbaros.Files.desktop")
        );
        parsed.set_default("text/plain", "custom-editor.desktop");
        let serialized = parsed.serialize();
        let reparsed = MimeApps::parse(&serialized);
        assert_eq!(
            reparsed.get_default("inode/directory"),
            Some("com.crowbaros.Files.desktop")
        );
        assert_eq!(reparsed.get_default("text/plain"), Some("custom-editor.desktop"));
        assert!(serialized.contains("[Added Associations]\ntext/plain=foot.desktop\n"));
    }

    #[test]
    fn atomic_category_update_writes_all_category_mimes() {
        let dir = std::env::temp_dir().join(format!("crowbar-mime-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("mimeapps.list");
        set_category_default_at(&path, AppCategory::Browser, "firefox.desktop").unwrap();
        let parsed = MimeApps::parse(&fs::read_to_string(&path).unwrap());
        assert_eq!(parsed.get_default("x-scheme-handler/http"), Some("firefox.desktop"));
        assert_eq!(parsed.get_default("x-scheme-handler/https"), Some("firefox.desktop"));
        assert_eq!(parsed.get_default("text/html"), Some("firefox.desktop"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_installed_ghostty_can_be_chosen_as_the_terminal() {
        let temp = tempfile::TempDir::new().unwrap();
        let dir = temp.path();
        let apps = dir.join("applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join("com.mitchellh.ghostty.desktop"),
            "[Desktop Entry]\nType=Application\nName=Ghostty\nExec=ghostty\nCategories=System;TerminalEmulator;\n",
        )
        .unwrap();
        fs::write(
            apps.join("foot.desktop"),
            "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nCategories=System;TerminalEmulator;\n",
        )
        .unwrap();
        let paths = DefaultAppsPaths {
            user_mimeapps: Some(dir.join("mimeapps.list")),
            system_mimeapps: dir.join("system-mimeapps.list"),
            desktop_dirs: vec![apps],
        };
        let terminal = |paths: &DefaultAppsPaths| {
            load_default_apps_from(paths)
                .into_iter()
                .find(|state| state.category == AppCategory::Terminal)
                .unwrap()
        };

        let before = terminal(&paths);
        assert_eq!(before.current, None);
        let names: Vec<_> = before.candidates.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Foot", "Ghostty"]);

        set_category_default_at(
            paths.user_mimeapps.as_ref().unwrap(),
            AppCategory::Terminal,
            "com.mitchellh.ghostty.desktop",
        )
        .unwrap();
        assert_eq!(
            terminal(&paths).current.as_deref(),
            Some("com.mitchellh.ghostty.desktop")
        );
        let written = fs::read_to_string(paths.user_mimeapps.as_ref().unwrap()).unwrap();
        assert_eq!(
            crowbar_actions::apps::default_apps_for(&written, crowbar_actions::apps::TERMINAL_HANDLER),
            ["com.mitchellh.ghostty.desktop"]
        );
    }

    #[test]
    fn a_launcher_entry_is_a_candidate_whatever_its_type_or_try_exec_and_keeps_every_repeated_key() {
        let read = |text: &str| parse_desktop_entry("a.desktop".into(), text);
        let info = read(
            "[Desktop Entry]\nType=Link\nName=First\nName=Second\nName[en_US]=Third\nTryExec=no-such-crowbar-tool\n\
             OnlyShowIn=GNOME;\nNotShowIn=CrowbarOS;\nMimeType=text/html;\nMimeType=text/html; text/plain\n\
             Categories=WebBrowser;\nCategories=Network;\n[Desktop Action new]\nName=Other\nMimeType=image/png;\n",
        )
        .unwrap();
        assert_eq!(info.desktop_id, "a.desktop");
        assert_eq!(info.name, "First");
        assert_eq!(info.mimes, ["text/html", "text/html", "text/plain"]);
        assert_eq!(info.categories, ["WebBrowser", "Network"]);

        let unnamed = read("[Desktop Entry]\nName[en_US]=Localized\n").unwrap();
        assert_eq!(unnamed.name, "a");
        assert!(unnamed.mimes.is_empty() && unnamed.categories.is_empty());
        assert_eq!(read("Name=Outside\n").unwrap().name, "a");
    }

    #[test]
    fn a_launcher_entry_hidden_in_any_case_or_on_any_line_is_no_candidate() {
        let read =
            |hidden: &str| parse_desktop_entry("a.desktop".into(), &format!("[Desktop Entry]\nName=A\n{hidden}"));
        for hidden in [
            "Hidden=true\n",
            "Hidden=TRUE\n",
            "NoDisplay=True\n",
            "Hidden=true\nHidden=false\n",
            "NoDisplay = true \nNoDisplay=false\n",
        ] {
            assert!(read(hidden).is_none(), "{hidden:?}");
        }
        for shown in [
            "Hidden=false\n",
            "#Hidden=true\n",
            "Hidden=yes\n",
            "[Desktop Action new]\nHidden=true\n",
        ] {
            assert!(read(shown).is_some(), "{shown:?}");
        }
    }

    #[test]
    fn a_line_that_opens_a_bracket_and_never_closes_it_does_not_end_the_main_group() {
        let info = parse_desktop_entry(
            "a.desktop".into(),
            "[Desktop Entry]\nName=A\n[oops\nMimeType=text/html;\n[Other]\nMimeType=text/plain;\n",
        )
        .unwrap();
        assert_eq!(info.mimes, ["text/html"]);
        assert!(
            parse_desktop_entry(
                "a.desktop".into(),
                "[Desktop Entry]\nName=A\n[Desktop Entry] again\nHidden=true\n"
            )
            .is_none()
        );
    }
}
