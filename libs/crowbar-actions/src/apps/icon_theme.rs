// SPDX-License-Identifier: MIT
//! Reads a freedesktop icon theme: its name, the themes behind it and its folders of app icons.

use crowbar_protocol::launcher::ICON_EDGE;
use crowbar_theme::icons::PackName;
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
};

/// The file that describes an icon theme, in its folder.
pub const INDEX_FILE: &str = "index.theme";
const MAX_INDEX_BYTES: u64 = 256 << 10;
const MAX_FOLDERS: usize = 48;
const MAX_PARENTS: usize = 4;

/// What the index of one icon theme says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IconTheme {
    pub name: String,
    pub hidden: bool,
    /// Its folders of app icons, the ones nearest to the drawn size first.
    pub folders: Vec<PathBuf>,
    inherits: Vec<PackName>,
}

struct Section<'a> {
    size: u32,
    scale: u32,
    scalable: bool,
    context: &'a str,
}

fn inside(folder: &str) -> Option<PathBuf> {
    let path = Path::new(folder);
    (!folder.is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))).then(|| path.to_owned())
}

impl IconTheme {
    fn parse(text: &str) -> Self {
        let mut theme = Self::default();
        let mut sections: Vec<(&str, Section<'_>)> = Vec::new();
        let mut listed = Vec::new();
        let mut current = "";
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                current = name;
                let section = Section {
                    size: 0,
                    scale: 1,
                    scalable: false,
                    context: "",
                };
                sections.push((name, section));
                continue;
            }
            let Some((key, value)) = line.split_once('=').map(|(key, value)| (key.trim(), value.trim())) else {
                continue;
            };
            if current == "Icon Theme" {
                match key {
                    "Name" => theme.name = value.chars().filter(|ch| !ch.is_control()).take(64).collect(),
                    "Hidden" => theme.hidden = value == "true",
                    "Inherits" => {
                        let parents = value.split(',').filter_map(|parent| PackName::new(parent.trim()).ok());
                        theme.inherits = parents.take(MAX_PARENTS).collect();
                    }
                    "Directories" | "ScaledDirectories" => listed.extend(value.split(',').map(str::trim)),
                    _ => {}
                }
            } else if let Some((_, section)) = sections.last_mut() {
                match key {
                    "Size" => section.size = value.parse().unwrap_or(0),
                    "Scale" => section.scale = value.parse().unwrap_or(1),
                    "Type" => section.scalable = value == "Scalable",
                    "Context" => section.context = value,
                    _ => {}
                }
            }
        }
        let mut folders: Vec<_> = sections
            .iter()
            .filter(|(folder, section)| {
                listed.contains(folder)
                    && (section.context.eq_ignore_ascii_case("Applications")
                        || section.context.is_empty() && folder.ends_with("apps"))
                    && !folder.contains("symbolic")
            })
            .filter_map(|(folder, section)| {
                let pixels = section.size.saturating_mul(section.scale);
                let rank = match pixels {
                    _ if section.scalable => (0, 0),
                    size if size >= ICON_EDGE => (1, size - ICON_EDGE),
                    size => (2, ICON_EDGE - size),
                };
                inside(folder).map(|folder| (rank, folder))
            })
            .collect();
        folders.sort();
        theme.folders = folders
            .into_iter()
            .map(|(_, folder)| folder)
            .take(MAX_FOLDERS)
            .collect();
        theme
    }

    fn read(root: &Path) -> Option<Self> {
        let (file, _) = crowbar_fs::open_regular_nonblock(&root.join(INDEX_FILE), Some(MAX_INDEX_BYTES)).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_INDEX_BYTES).read_to_end(&mut bytes).ok()?;
        Some(Self::parse(&String::from_utf8_lossy(&bytes)))
    }
}

/// An icon theme and the folders that hold it, the person's first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundTheme {
    pub theme: IconTheme,
    /// Each folder with whether only root may change it.
    pub places: Vec<(PathBuf, bool)>,
}

pub(super) fn find(roots: &[(PathBuf, bool)], name: PackName) -> Option<FoundTheme> {
    let places: Vec<_> = roots
        .iter()
        .map(|(folder, system)| (folder.join(name.as_str()), *system))
        .filter(|(folder, _)| folder.is_dir())
        .collect();
    let theme = places.iter().find_map(|(folder, _)| IconTheme::read(folder))?;
    Some(FoundTheme { theme, places })
}

pub(super) fn app_folders(roots: &[(PathBuf, bool)], name: PackName) -> Vec<(PathBuf, bool)> {
    let mut names = vec![name];
    let mut found = Vec::new();
    let mut next = 0;
    while let Some(&name) = names.get(next) {
        next += 1;
        let Some(FoundTheme { theme, places }) = find(roots, name) else {
            continue;
        };
        for folder in &theme.folders {
            found.extend(places.iter().map(|(place, system)| (place.join(folder), *system)));
        }
        for parent in theme.inherits {
            if names.len() <= MAX_PARENTS && !names.contains(&parent) {
                names.push(parent);
            }
        }
    }
    found.truncate(MAX_FOLDERS);
    found
}
