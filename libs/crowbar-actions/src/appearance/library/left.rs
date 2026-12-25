// SPDX-License-Identifier: MIT

use super::{PICTURE_LIMIT, pictures::raster, source::sourced};
use crate::appearance::{AppearancePaths, hex};
use crowbar_ipc::root_helper::unseen;
use crowbar_theme::{images, store::releases::Remote, validate_filename, validate_slug};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read as _},
    os::fd::AsRawFd as _,
    path::{Path, PathBuf},
    sync::Arc,
};

const FOLDER: &str = "wallpapers-left";
const MAX_NOTE: u64 = 64 * 1024;
/// The most bytes of all wallpapers of an imported theme.
pub(super) const MAX_ART: u64 = 128 * 1024 * 1024;

/// Wallpapers that were not read because of their size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallpapersLeft {
    pub count: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RemotePicture {
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) executable: bool,
    /// What Git calls the contents, so a picture is known again wherever it came from.
    pub(super) blob: String,
}

/// The wallpapers of a theme on GitHub at one commit, listed and not yet read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemotePictures {
    pub(super) project: String,
    pub(super) commit: String,
    pub(super) files: Vec<RemotePicture>,
}

/// Whether a wallpaper with this name can be asked for, kept and shown.
pub(super) fn is_picture_name(name: &str) -> bool {
    validate_filename(name).is_ok() && !name.contains(unseen) && raster(Path::new(name)).is_some()
}

impl RemotePictures {
    /// Whether both are the wallpapers of the same version of a repository.
    pub fn same_as(&self, other: &Self) -> bool {
        self.project == other.project && self.commit == other.commit
    }

    pub fn left(&self) -> WallpapersLeft {
        WallpapersLeft {
            count: self.files.len(),
            bytes: self.files.iter().map(|file| file.size).sum(),
        }
    }

    fn kept(market: &Path, theme: &str) -> Option<Self> {
        let place = Path::new(FOLDER).join(named(theme));
        let (file, _) = crowbar_fs::open_regular_beneath_nofollow(market, &place, Some(MAX_NOTE)).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_NOTE).read_to_end(&mut bytes).ok()?;
        let note: Self = serde_json::from_slice(&bytes).ok()?;
        note.is_sound().then_some(note)
    }

    fn is_sound(&self) -> bool {
        let project = format!("https://github.com/{}", self.project);
        let names: BTreeSet<_> = self.files.iter().map(|file| &file.name).collect();
        let fits = |file: &RemotePicture| {
            is_picture_name(&file.name) && (1..=images::MAX_FILE).contains(&file.size) && hex(&file.blob, 40)
        };
        Remote::github_project(&project).is_some()
            && hex(&self.commit, 40)
            && (1..=PICTURE_LIMIT).contains(&self.files.len())
            && names.len() == self.files.len()
            && self.files.iter().all(fits)
            && self.left().bytes <= MAX_ART
    }
}

fn named(theme: &str) -> String {
    format!("{theme}.json")
}

/// The folder of the notes, held open so that nothing in it is reached through a link.
struct Notes {
    folder: File,
}

impl Notes {
    fn open(market: &Path) -> io::Result<Self> {
        let folder = crowbar_fs::open_dir_beneath_nofollow(market, Path::new(FOLDER))?;
        Ok(Self { folder })
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.folder.as_raw_fd()))
    }

    fn drop_all_but(&self, is_wanted: impl Fn(&str) -> bool) {
        for note in fs::read_dir(self.path()).into_iter().flatten().flatten() {
            let name = note.file_name();
            let theme = name.to_str().and_then(|name| name.strip_suffix(".json"));
            if theme.is_some_and(|theme| !is_wanted(theme)) {
                let _ = fs::remove_file(note.path());
            }
        }
    }
}

/// Keep in the cache which wallpapers this theme, as it was just saved, still lacks from its
/// import, or that it lacks none. The caller holds the library's lock. Without the note only the
/// offer to download them is lost.
pub(super) fn keep(paths: &AppearancePaths, theme: &str, left: Option<&RemotePictures>) {
    let Some(market) = paths.marketplace_cache() else {
        return;
    };
    if left.is_some() {
        let _ = crowbar_fs::ensure_dir(&market.join(FOLDER), 0o700);
    }
    let Ok(notes) = Notes::open(&market) else { return };
    let store = paths.theme_store();
    notes.drop_all_but(|noted| {
        let is_known = || validate_slug(noted).is_ok() && store.get_theme(noted).is_some();
        if noted == theme { left.is_some() } else { is_known() }
    });
    if let Some(Ok(bytes)) = left.map(serde_json::to_vec) {
        let _ = crowbar_fs::write_private_atomic(&notes.path().join(named(theme)), &bytes);
    }
}

/// The wallpapers that the theme with these credits still lacks from its import. This reads the
/// cache and never the network.
pub(super) fn of(paths: &AppearancePaths, theme: &str, credits: Option<&str>) -> Option<Arc<RemotePictures>> {
    let source = sourced(credits?)?;
    let left = RemotePictures::kept(&paths.marketplace_cache()?, theme)?;
    (source.project == left.project && left.commit.starts_with(source.commit)).then(|| Arc::new(left))
}
