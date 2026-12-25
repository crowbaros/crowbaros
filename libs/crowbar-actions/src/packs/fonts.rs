// SPDX-License-Identifier: MIT

use super::{
    PACKS, Pack, Packs,
    catalog::font_family,
    store::{self, FolderTimes, Piece, Receipt},
};
use crate::ActionError;
use crowbar_theme::{
    fontconfig::{self, Face, PERSONAL_FONTS},
    icons::AppIcons,
    typography::{FontEdits, FontName},
};
use rustix::fs::{MemfdFlags, memfd_create};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const ADDED: &str = "added";
const MOST_FILE_BYTES: u64 = 64 << 20;
const MOST_FILES: usize = 128;
const MOST_ADDED_BYTES: u64 = 512 << 20;
const MOST_FAMILIES: usize = 4096;
const STDIN: &str = "/dev/stdin";

/// Where an installed font comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontSource {
    /// CrowbarOS carries it.
    Bundled,
    /// An install of this catalog entry.
    Pack(String),
    /// The person's own files, added through CrowbarOS.
    Added,
    /// The system, or a folder the person looks after.
    System,
}

impl FontSource {
    pub fn removable(&self) -> bool {
        matches!(self, Self::Pack(_) | Self::Added)
    }
}

/// One installed font family.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontFamily {
    pub name: FontName,
    /// It carries the symbols of Nerd Fonts, which terminal prompts draw.
    pub symbols: bool,
    pub source: FontSource,
}

/// What came of adding font files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddedFonts {
    pub names: Vec<FontName>,
    /// Whether any file is new.
    pub changed: bool,
    /// The files left out because they hold no font, by name.
    pub refused: Vec<String>,
    /// The files left out because they could not be read, by name.
    pub unread: Vec<String>,
}

/// What removing a font took away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedFont {
    /// Every family its files held. None when every file stayed.
    pub names: Vec<FontName>,
    /// The files that were changed since they were added, by name. They stayed.
    pub kept: Vec<String>,
    /// Whether the files are in the Trash, as the person's own are.
    pub trashed: bool,
}

fn unavailable() -> ActionError {
    ActionError::unavailable("Could not read the installed fonts.")
}

fn in_memory(bytes: &[u8]) -> io::Result<File> {
    let mut file = File::from(memfd_create("font", MemfdFlags::CLOEXEC)?);
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

pub(super) fn scanned(program: &str, bytes: &[u8]) -> Result<String, ActionError> {
    if !fontconfig::is_font(bytes) {
        return Ok(String::new());
    }
    let output = Command::new(program)
        .args(fontconfig::scan_args())
        .arg(STDIN)
        .stdin(in_memory(bytes).map_err(|_| unavailable())?)
        .stderr(Stdio::null())
        .output()
        .map_err(|_| unavailable())?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn families_of(faces: Vec<Face>) -> Vec<FontName> {
    let mut names: Vec<_> = faces.into_iter().map(|face| face.family).collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn file_name(path: &Path) -> Option<String> {
    let kind = path.extension()?.to_str()?.to_ascii_lowercase();
    let stem: String = path
        .file_stem()?
        .to_str()?
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "-_+".contains(ch) {
                ch
            } else {
                '-'
            }
        })
        .take(96)
        .collect();
    let stem = stem.trim_matches('-');
    (["ttf", "otf", "ttc", "otc"].contains(&kind.as_str()) && !stem.is_empty()).then(|| format!("{stem}.{kind}"))
}

fn shown(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect()
}

impl Packs {
    pub(super) fn added_folder(&self) -> PathBuf {
        self.home.join(PERSONAL_FONTS).join(store::folder_name(ADDED))
    }

    /// Every installed font CrowbarOS can use, the interface's and then the even ones, each list
    /// with the bundled font first and the rest by name.
    pub fn fonts(&self) -> Result<[Vec<FontFamily>; 2], ActionError> {
        self.fonts_with(fontconfig::LIST_PATH)
    }

    pub(super) fn fonts_with(&self, program: &str) -> Result<[Vec<FontFamily>; 2], ActionError> {
        let faces = self.faces_listed(program, fontconfig::list_args())?;
        if faces.is_empty() {
            return Err(unavailable());
        }
        Ok(self.families(&faces))
    }

    pub(super) fn faces_listed(&self, program: &str, args: [String; 3]) -> Result<Vec<Face>, ActionError> {
        let output = Command::new(program)
            .args(args)
            .env("HOME", &self.home)
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .output()
            .map_err(|_| unavailable())?;
        Ok(fontconfig::read_faces(&String::from_utf8_lossy(&output.stdout)))
    }

    pub(super) fn families(&self, faces: &[Face]) -> [Vec<FontFamily>; 2] {
        let owned = self.owned();
        let mut families = BTreeMap::<FontName, (FontFamily, bool)>::new();
        for face in faces {
            let source = owned.get(&face.file).cloned().unwrap_or(FontSource::System);
            let (family, monospace) = families.entry(face.family).or_insert_with(|| {
                let family = FontFamily {
                    name: face.family,
                    symbols: face.symbols,
                    source: source.clone(),
                };
                (family, true)
            });
            if source == FontSource::Added || family.source == FontSource::System {
                family.source = source;
            }
            *monospace &= face.monospace;
        }
        for (name, monospace) in [(FontName::INTERFACE, false), (FontName::MONOSPACE, true)] {
            let bundled = FontFamily {
                name,
                symbols: false,
                source: FontSource::Bundled,
            };
            families.insert(name, (bundled, monospace));
        }
        let mut lists = [Vec::new(), Vec::new()];
        for (family, monospace) in families.into_values().take(MOST_FAMILIES) {
            lists[usize::from(monospace)].push(family);
        }
        for list in &mut lists {
            list.sort_by_key(|family| (!family.name.is_bundled(), family.name.as_str().to_lowercase()));
        }
        lists
    }

    fn owned(&self) -> HashMap<PathBuf, FontSource> {
        let mut owned = HashMap::new();
        for pack in PACKS.iter().filter(|pack| pack.is_font() && self.has(pack)) {
            let folder = self.folder(pack);
            let files = Receipt::read(&folder, pack.id)
                .into_iter()
                .flat_map(|receipt| receipt.files);
            owned.extend(files.map(|file| (folder.join(file.path), FontSource::Pack(pack.id.into()))));
        }
        let folder = self.added_folder();
        let files = Receipt::read(&folder, ADDED)
            .into_iter()
            .flat_map(|receipt| receipt.files);
        let whole = files.filter(|file| file.agrees(&folder));
        owned.extend(whole.map(|file| (folder.join(file.path), FontSource::Added)));
        owned
    }

    fn font_named(&self, program: &str, name: FontName) -> Result<FontName, ActionError> {
        if name.is_bundled() {
            return Ok(name);
        }
        let wanted = font_family(name.as_str());
        self.fonts_with(program)?
            .iter()
            .flatten()
            .map(|family| family.name)
            .find(|known| known.as_str().eq_ignore_ascii_case(wanted))
            .ok_or_else(|| {
                ActionError::invalid_input(format!(
                    "No font named {name} is installed. Choose one from fonts list, or install it first."
                ))
            })
    }

    /// Refuse a font or an icon pack that is not installed, and take a font by its own capitals.
    pub fn check_choices(&self, fonts: &mut FontEdits, icons: Option<AppIcons>) -> Result<(), ActionError> {
        self.check_choices_with(fontconfig::LIST_PATH, fonts, icons)
    }

    pub(super) fn check_choices_with(
        &self,
        program: &str,
        fonts: &mut FontEdits,
        icons: Option<AppIcons>,
    ) -> Result<(), ActionError> {
        for name in [&mut fonts.interface, &mut fonts.monospace].into_iter().flatten() {
            *name = self.font_named(program, *name)?;
        }
        match icons.and_then(|icons| icons.pack()) {
            Some(pack) if self.icon_folders().theme(pack).is_none() => Err(ActionError::invalid_input(format!(
                "No icon pack named {pack} is installed. Choose one from icon-packs list, or install it first."
            ))),
            _ => Ok(()),
        }
    }

    /// Copy the person's own font files into their fonts. Files that hold no font are left out.
    pub fn add_fonts(&self, files: &[PathBuf]) -> Result<AddedFonts, ActionError> {
        self.add_fonts_with(fontconfig::SCAN_PATH, files)
    }

    pub(super) fn add_fonts_with(&self, program: &str, files: &[PathBuf]) -> Result<AddedFonts, ActionError> {
        if files.is_empty() || files.len() > MOST_FILES {
            return Err(ActionError::invalid_input(format!(
                "Choose 1 to {MOST_FILES} font files."
            )));
        }
        let mut added = AddedFonts::default();
        let mut pieces = Vec::new();
        let mut left = MOST_ADDED_BYTES;
        for path in files {
            let Ok(bytes) = crowbar_fs::read_regular_bounded(path, MOST_FILE_BYTES) else {
                added.unread.push(shown(path));
                continue;
            };
            let fonts = families_of(fontconfig::read_faces(&scanned(program, &bytes)?));
            let Some(name) = file_name(path).filter(|_| !fonts.is_empty()) else {
                added.refused.push(shown(path));
                continue;
            };
            left = left.checked_sub(bytes.len() as u64).ok_or_else(|| {
                ActionError::invalid_input(
                    "These files are too large to add at once. Choose fewer. Nothing was installed.",
                )
            })?;
            added.names.extend(
                fonts
                    .iter()
                    .filter(|name| !added.names.contains(name))
                    .collect::<Vec<_>>(),
            );
            pieces.push(Piece {
                fonts,
                ..Piece::new(name, bytes)
            });
        }
        if added.names.is_empty() {
            return Err(ActionError::invalid_input(
                match (&added.refused[..], &added.unread[..]) {
                    ([], [one]) => format!("Could not read {one}."),
                    ([], _) => "Could not read any of these files.".into(),
                    ([one], []) => format!("{one} is not a font. Choose a TTF, OTF or TTC file."),
                    _ => "None of these files is a font. Choose TTF, OTF or TTC files.".into(),
                },
            ));
        }
        added.changed = self.place_added(pieces)?;
        Ok(added)
    }

    fn place_added(&self, pieces: Vec<Piece>) -> Result<bool, ActionError> {
        let folder = self.added_folder();
        if Receipt::read(&folder, ADDED).is_none() {
            store::in_the_way(&folder, ADDED)?;
        }
        let store = self.store().map_err(|error| store::failure(&error))?;
        let receipt = Receipt::read(&folder, ADDED);
        let before = receipt.clone().map_or_else(Vec::new, |receipt| receipt.files);
        let mut taken: Vec<_> = before
            .iter()
            .map(|file| (file.path.clone(), file.agrees(&folder).then(|| file.sha256.clone())))
            .collect();
        let mut new = Vec::new();
        for mut piece in pieces {
            let digest = piece.entry().sha256;
            if taken.iter().any(|(_, known)| *known == Some(digest.clone())) {
                continue;
            }
            piece.path = free_name(&piece.path, |name| {
                taken.iter().any(|(path, _)| path == name) || folder.join(name).symlink_metadata().is_ok()
            })?;
            taken.push((piece.path.clone(), Some(digest)));
            new.push(piece);
        }
        if new.is_empty() {
            return Ok(false);
        }
        match receipt {
            Some(receipt) => store.extend(&receipt, &new, &folder)?,
            None => store.publish(ADDED, &new, &folder)?,
        }
        Ok(true)
    }

    /// Take away the font a name stands for: an added font of this family, as the lists show it, or
    /// else an install of the catalog's font with this ID or name. Nothing else of the name goes.
    pub fn remove_font(&self, name: &str) -> Result<Option<RemovedFont>, ActionError> {
        if let Ok(family) = FontName::new(name)
            && let Some(removed) = self.remove_added(family)?
        {
            return Ok(Some(removed));
        }
        let named = |pack: &&Pack| pack.is_font() && [pack.id, pack.name, pack.family].contains(&name);
        let Some(pack) = PACKS.iter().find(named) else {
            return Ok(None);
        };
        Ok(self.remove(pack)?.then(|| RemovedFont {
            names: FontName::new(pack.family).into_iter().collect(),
            kept: Vec::new(),
            trashed: false,
        }))
    }

    /// Move the added files that hold this family to the Trash, with every other family in them.
    pub fn remove_added(&self, family: FontName) -> Result<Option<RemovedFont>, ActionError> {
        let folder = self.added_folder();
        if Receipt::read(&folder, ADDED).is_none() {
            return Ok(None);
        }
        let _store = self.store().map_err(|error| store::not_removed(&error))?;
        let Some(mut receipt) = Receipt::read(&folder, ADDED) else {
            return Ok(None);
        };
        let times = FolderTimes::before(&folder);
        let trash = crowbar_fs::trash::home_trash(&self.home);
        let (mut names, mut changed) = (Vec::new(), Vec::new());
        let mut failed = false;
        receipt.files.retain(|file| {
            if failed || !file.fonts.contains(&family) {
                return true;
            }
            if !file.agrees(&folder) {
                if folder.join(&file.path).symlink_metadata().is_ok() {
                    changed.push(file.path.clone());
                }
                return true;
            }
            failed = crowbar_fs::trash::move_to_trash_in(&folder.join(&file.path), &trash).is_err();
            if !failed {
                names.extend(&file.fonts);
            }
            failed
        });
        let kept = receipt.keep(&folder);
        times.pass_every_earlier_one();
        if failed || kept.is_err() {
            return Err(ActionError::io("Could not move the font to the Trash."));
        }
        names.sort_unstable();
        names.dedup();
        Ok((!names.is_empty() || !changed.is_empty()).then_some(RemovedFont {
            names,
            kept: changed,
            trashed: true,
        }))
    }
}

fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> Result<String, ActionError> {
    let (stem, kind) = name.rsplit_once('.').unwrap_or((name, "ttf"));
    let names = (2..=MOST_FILES).map(|number| format!("{stem}-{number}.{kind}"));
    std::iter::once(name.to_owned())
        .chain(names)
        .find(|name| !taken(name))
        .ok_or_else(|| ActionError::conflict("Too many files with this name are added already."))
}
