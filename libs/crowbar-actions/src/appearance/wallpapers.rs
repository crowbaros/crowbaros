// SPDX-License-Identifier: MIT
//! Every wallpaper the person can choose: those of all themes and their own pictures.

use super::{AppearancePaths, BackgroundPreview, library::Picture, revision::store_error};
use crate::ActionError;
use crowbar_theme::{
    images,
    store::is_background_name,
    wallpaper::{Plain, Source},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

const GENERATED_FOLDER: &str = "Generated";
const NAME_WORDS: usize = 6;
const JOINING_WORDS: [&str; 16] = [
    "a", "an", "and", "as", "at", "by", "for", "from", "in", "of", "on", "or", "over", "the", "to", "with",
];

/// One picture, wherever it is found. A picture that several themes share is listed once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallpaperFile {
    /// Every place that has this picture. The first one is the picture's ID.
    pub places: Vec<Source>,
    /// The names of the themes that have it.
    pub themes: Vec<String>,
    pub file: PathBuf,
}

impl WallpaperFile {
    pub fn source(&self) -> &Source {
        &self.places[0]
    }

    /// The person's copy of this picture, which can be removed.
    pub fn own(&self) -> Option<&Source> {
        self.places.iter().find(|place| place.is_own())
    }

    pub fn is_generated(&self) -> bool {
        self.places.iter().any(|place| matches!(place, Source::Generated(_)))
    }

    pub fn is_added(&self) -> bool {
        self.places.iter().any(|place| matches!(place, Source::Added(_)))
    }

    /// Where the picture comes from, in a few words that fit beside its name.
    pub fn origin(&self) -> String {
        match self.themes.as_slice() {
            [] if self.is_generated() => "Generated".into(),
            [] => "Your image".into(),
            [theme] => theme.clone(),
            [theme, other] => format!("{theme} and {other}"),
            [theme, rest @ ..] => format!("{theme} and {} more", rest.len()),
        }
    }

    pub fn in_theme(&self, theme: &str) -> bool {
        let of_theme = |place: &Source| matches!(place, Source::Theme { id, .. } if id == theme);
        self.places.iter().any(of_theme)
    }
}

impl AppearancePaths {
    fn own_folder(&self, generated: bool) -> PathBuf {
        if generated {
            self.pictures_dir.join(GENERATED_FOLDER)
        } else {
            self.pictures_dir.clone()
        }
    }

    pub(super) fn own_wallpaper(&self, source: &Source) -> Result<PathBuf, ActionError> {
        let generated = matches!(source, Source::Generated(_));
        let path = self.own_folder(generated).join(source.file());
        if !source.is_own()
            || !names_a_picture(source.file())
            || !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
        {
            return Err(ActionError::invalid_input(
                "This picture is no longer among your wallpapers.",
            ));
        }
        Ok(path)
    }
}

fn names_a_picture(name: &str) -> bool {
    is_background_name(&name.to_ascii_lowercase())
}

fn kept_picture(entry: &fs::DirEntry) -> Option<(String, fs::Metadata)> {
    let name = entry.file_name().into_string().ok()?;
    let meta = entry.metadata().ok()?;
    (names_a_picture(&name) && meta.is_file()).then_some((name, meta))
}

fn own_pictures(paths: &AppearancePaths, generated: bool) -> Vec<(Source, PathBuf)> {
    let mut found: Vec<(SystemTime, String, PathBuf)> = fs::read_dir(paths.own_folder(generated))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let (name, meta) = kept_picture(&entry)?;
            Some((meta.modified().ok()?, name, entry.path()))
        })
        .collect();
    found.sort_by(|(at, name, _), (other, next, _)| other.cmp(at).then_with(|| name.cmp(next)));
    let source = if generated { Source::Generated } else { Source::Added };
    found.into_iter().map(|(_, name, path)| (source(name), path)).collect()
}

#[derive(Default)]
struct Merged {
    files: Vec<WallpaperFile>,
    seen: HashMap<(u64, u64), usize>,
    by_length: HashMap<u64, Vec<usize>>,
    digests: HashMap<usize, Option<[u8; 32]>>,
}

fn digest(path: &Path) -> Option<[u8; 32]> {
    Some(Sha256::digest(images::read(path).ok()?).into())
}

impl Merged {
    fn digest(&mut self, index: usize) -> Option<[u8; 32]> {
        let file = &self.files[index].file;
        *self.digests.entry(index).or_insert_with(|| digest(file))
    }

    fn twin(&mut self, path: &Path, length: u64) -> Option<usize> {
        let alike = self.by_length.get(&length)?.clone();
        let own = digest(path)?;
        alike.into_iter().find(|&index| self.digest(index) == Some(own))
    }

    fn add(&mut self, place: Source, theme: Option<&str>, path: PathBuf) {
        let Ok(meta) = fs::metadata(&path) else { return };
        let identity = (meta.dev(), meta.ino());
        let known = self.seen.get(&identity).copied();
        let index = known.or_else(|| self.twin(&path, meta.len())).unwrap_or_else(|| {
            self.files.push(WallpaperFile {
                places: Vec::new(),
                themes: Vec::new(),
                file: path,
            });
            let index = self.files.len() - 1;
            self.by_length.entry(meta.len()).or_default().push(index);
            index
        });
        self.seen.insert(identity, index);
        let file = &mut self.files[index];
        if !file.places.contains(&place) {
            file.places.push(place);
        }
        if let Some(theme) = theme
            && !file.themes.iter().any(|name| name == theme)
        {
            file.themes.push(theme.to_owned());
        }
    }
}

/// Find every wallpaper: the applied theme's, then the person's own from newest to oldest, then
/// those of the other themes. This reads folders, so call it on a worker.
pub fn wallpapers(paths: &AppearancePaths) -> Vec<WallpaperFile> {
    let store = paths.theme_store();
    let applied = store
        .display_appearance()
        .map_or_else(|_| String::new(), |saved| saved.theme_id().to_owned());
    let (current, others): (Vec<_>, Vec<_>) = store.list_themes().into_iter().partition(|theme| theme.id == applied);
    let mut merged = Merged::default();
    let add_themes = |themes: &[crowbar_theme::Theme], merged: &mut Merged| {
        for theme in themes {
            for name in &theme.backgrounds {
                if let Some(path) = store.resolve_background_path(theme, Some(name)) {
                    let place = Source::Theme {
                        id: theme.id.clone(),
                        file: name.clone(),
                    };
                    merged.add(place, Some(&theme.name), path);
                }
            }
        }
    };
    add_themes(&current, &mut merged);
    for generated in [true, false] {
        for (source, path) in own_pictures(paths, generated) {
            merged.add(source, None, path);
        }
    }
    add_themes(&others, &mut merged);
    merged.files
}

/// The width and height of the picture in a wallpaper file, or of the one that the saved desktop's
/// pixels were made from. This reads the file, so call it on a worker.
pub fn wallpaper_size(file: &Path) -> Option<(u32, u32)> {
    images::size(&images::read(file).ok()?).ok()
}

/// Decode a wallpaper file, or the saved desktop's pixels, at a size that covers this many pixels,
/// with the width and height that [`wallpaper_size`] gives. This blocks, so call it on a worker.
pub fn wallpaper_pixels(file: &Path, width: u32, height: u32) -> Result<(BackgroundPreview, (u32, u32)), ActionError> {
    BackgroundPreview::covering(&images::read(file).map_err(ActionError::io)?, width, height)
}

fn refused(message: String) -> ActionError {
    if message.contains("40 megapixel") {
        ActionError::invalid_input("This picture has more than 40 megapixels. Make it smaller, then add it again.")
    } else if message.contains("64 MiB") {
        ActionError::invalid_input("This picture is larger than 64 MiB. Make it smaller, then add it again.")
    } else {
        ActionError::invalid_input("This picture is damaged or not a PNG, JPEG, WebP, GIF, BMP or TIFF file.")
    }
}

fn store_picture(paths: &AppearancePaths, generated: bool, name: &str, bytes: &[u8]) -> Result<Source, ActionError> {
    let folder = &paths.own_folder(generated);
    let source = if generated { Source::Generated } else { Source::Added };
    let failed = |error: io::Error| store_error(io::Error::other(format!("Could not keep this picture: {error}")));
    crowbar_fs::ensure_dir(folder, 0o700).map_err(failed)?;
    let mut kept = fs::read_dir(folder)
        .map_err(failed)?
        .flatten()
        .filter_map(|entry| kept_picture(&entry))
        .filter(|(_, meta)| meta.len() == bytes.len() as u64);
    let same = |(name, _): &(String, _)| images::read(&folder.join(name)).is_ok_and(|kept| kept == bytes);
    if let Some((name, _)) = kept.find(same) {
        return Ok(source(name));
    }
    let mut copy = tempfile::Builder::new()
        .prefix(".wallpaper-")
        .tempfile_in(folder)
        .map_err(failed)?;
    copy.write_all(bytes).map_err(failed)?;
    copy.as_file().sync_all().map_err(failed)?;
    let saved = paths.theme_store().display_appearance().map_err(store_error)?;
    let shown: Vec<_> = saved.wallpaper_sources().collect();
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "png"));
    for number in 1..=9999 {
        let name = match number {
            1 => images::fitted_name(stem, &format!(".{extension}")),
            _ => images::fitted_name(stem, &format!("-{number}.{extension}")),
        };
        if shown.contains(&&source(name.clone())) {
            continue;
        }
        match copy.persist_noclobber(folder.join(&name)) {
            Ok(_) => return Ok(source(name)),
            Err(taken) if taken.error.kind() == io::ErrorKind::AlreadyExists => copy = taken.file,
            Err(error) => return Err(failed(error.error)),
        }
    }
    Err(ActionError::conflict("Too many of your wallpapers have this name."))
}

/// Copy a picture to the person's wallpapers and leave the original as it is. A picture that is
/// there already is not copied twice, and a new one never takes the name of a picture that the
/// desktop, the lock screen or Undo still shows. The desktop does not change.
pub fn add_wallpaper(paths: &AppearancePaths, args: &WallpaperAddArgs) -> Result<Source, ActionError> {
    if !args.path.is_absolute() {
        return Err(ActionError::invalid_input("Choose an absolute local image path."));
    }
    let bytes = images::read(&args.path).map_err(|message| {
        if message.contains("64 MiB.") && message.contains("exceeds") {
            refused(message)
        } else {
            ActionError::invalid_input(message)
        }
    })?;
    images::validate(&bytes).map_err(refused)?;
    let name = images::picture_name(&args.path, &bytes).map_err(ActionError::invalid_input)?;
    store_picture(paths, args.generated, &name, &bytes)
}

fn name_from(prompt: &str) -> String {
    let phrase = prompt
        .split(['.', ',', ';', ':', '\n'])
        .find(|part| !part.trim().is_empty());
    let slug = crowbar_theme::slugify(phrase.unwrap_or_default());
    let mut words: Vec<_> = slug
        .split('-')
        .filter(|word| !word.is_empty())
        .take(NAME_WORDS)
        .collect();
    while words.len() > 1 && words.last().is_some_and(|word| JOINING_WORDS.contains(word)) {
        words.pop();
    }
    if words.is_empty() {
        "wallpaper".into()
    } else {
        words.join("-")
    }
}

/// Keep a picture the Agent made, named after the words it was made from.
pub fn keep_generated(paths: &AppearancePaths, picture: &Picture, prompt: &str) -> Result<Source, ActionError> {
    let bytes = picture.verified_bytes()?;
    let stem = name_from(prompt);
    let extension = picture
        .name()
        .rsplit_once('.')
        .map_or("png", |(_, extension)| extension);
    let name = format!("{stem}.{extension}");
    store_picture(paths, true, &name, &bytes)
}

/// Move one of the person's own wallpapers to the Trash. A desktop or a lock screen that shows it keeps showing it.
pub fn remove_wallpaper(paths: &AppearancePaths, source: &Source) -> Result<(), ActionError> {
    if !source.is_own() {
        return Err(ActionError::invalid_input(
            "Only a picture you added or generated can be removed. Edit the theme to remove one of its wallpapers.",
        ));
    }
    let path = paths.own_wallpaper(source)?;
    crowbar_fs::move_to_trash_in(&path, &paths.trash)
        .map(drop)
        .map_err(|_| ActionError::io("Could not move this picture to the Trash. It is still among your wallpapers."))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperListArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperAddArgs {
    pub path: PathBuf,
    /// The picture was made by a Model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpaperRemoveArgs {
    pub wallpaper: String,
}

/// One wallpaper by the ID that `wallpaper set` takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperEntry {
    pub wallpaper: String,
    /// The themes that have this picture. The person's own pictures may be in none.
    pub themes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperList {
    /// The wallpaper on the desktop, or none for a picture that is not in this list.
    pub shown: Option<String>,
    /// The wallpaper on the lock screen, or none for a picture that is not in this list.
    pub lock_screen: Option<String>,
    pub wallpapers: Vec<WallpaperEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperRemoved {
    pub wallpaper: String,
}

/// List the plain wallpapers and every picture without any filesystem paths.
pub fn list_wallpapers(paths: &AppearancePaths) -> Result<WallpaperList, ActionError> {
    let saved = super::get(paths)?;
    let files = wallpapers(paths);
    let listed = |choice: Option<String>| {
        let choice = choice?;
        let Ok(source) = choice.parse::<Source>() else {
            return Some(choice);
        };
        let same = files.iter().find(|file| file.places.contains(&source));
        same.map(|file| file.source().to_string())
    };
    let (shown, lock_screen) = (
        listed(saved.wallpaper_choice),
        listed(saved.lock_screen.wallpaper_choice),
    );
    let plain = Plain::ALL.map(|kind| WallpaperEntry {
        wallpaper: format!("@{}", kind.label().to_lowercase()),
        themes: Vec::new(),
    });
    let pictures = files.into_iter().map(|file| WallpaperEntry {
        wallpaper: file.source().to_string(),
        themes: file.themes,
    });
    Ok(WallpaperList {
        shown,
        lock_screen,
        wallpapers: plain.into_iter().chain(pictures).collect(),
    })
}
