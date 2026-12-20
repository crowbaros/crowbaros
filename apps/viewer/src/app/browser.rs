// SPDX-License-Identifier: MIT

pub(super) mod grid;
pub(super) mod trash;

use crate::{
    file_kind::{Kind, kind},
    view_model,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_ITEMS: usize = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Group {
    Camera,
    Music,
    Documents,
    #[default]
    Single,
    Playlist,
}

impl Group {
    fn for_file(current: Kind, audio: bool) -> Self {
        match current {
            Kind::Pdf => Self::Documents,
            Kind::Audio => Self::Music,
            Kind::Video if audio => Self::Music,
            Kind::Video | Kind::Photo => Self::Camera,
            Kind::Other => Self::Single,
        }
    }
    fn includes(self, candidate: Kind) -> bool {
        match self {
            Self::Camera => matches!(candidate, Kind::Photo | Kind::Video),
            Self::Music => matches!(candidate, Kind::Audio | Kind::Video),
            Self::Documents => candidate == Kind::Pdf,
            Self::Playlist => true,
            Self::Single => false,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Collection {
    pub(super) paths: Arc<Vec<PathBuf>>,
    pub(super) folder: Option<PathBuf>,
    pub(super) selected: usize,
    pub(super) current: Option<usize>,
    group: Group,
    order: Arc<Vec<usize>>,
}

fn list(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for item in fs::read_dir(folder).map_err(|e| format!("Cannot read folder. {e}"))? {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        if kind(&path) != Kind::Other && item.file_type().is_ok_and(|t| t.is_file()) {
            if paths.len() == MAX_ITEMS {
                return Err("This folder has more than 10,000 items. Open a file directly.".into());
            }
            paths.push(path);
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

impl Collection {
    pub(super) fn open(paths: Vec<PathBuf>) -> Result<Self, String> {
        let mut paths = paths
            .into_iter()
            .map(|p| {
                view_model::parse_open_path(p.as_os_str())
                    .and_then(|p| std::path::absolute(p).map_err(|e| e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut folder = None;
        let mut current = Some(0);
        if let [path] = paths.as_slice() {
            if path.is_dir() {
                folder = Some(path.clone());
                current = None;
                paths = list(path)?;
            } else if let Some(parent) = path.parent() {
                let mut files = list(parent).unwrap_or_default();
                let index = files.binary_search(path).unwrap_or_else(|i| {
                    files.insert(i, path.clone());
                    i
                });
                current = Some(index);
                folder = Some(parent.to_owned());
                paths = files;
            }
        } else if paths.is_empty() || paths.len() > MAX_ITEMS {
            return Err("Choose between 1 and 10,000 files.".into());
        }
        let mut collection = Self {
            paths: Arc::new(paths),
            folder,
            current,
            selected: current.unwrap_or_default(),
            group: Group::Single,
            order: Arc::default(),
        };
        if let Some(index) = current {
            collection.select(index);
        }
        Ok(collection)
    }

    pub(super) fn select(&mut self, index: usize) {
        self.current = Some(index);
        self.selected = index;
        self.group = if self.folder.is_some() {
            Group::for_file(
                kind(&self.paths[index]),
                self.paths.iter().any(|p| kind(p) == Kind::Audio),
            )
        } else {
            Group::Playlist
        };
        self.rebuild_order(index);
    }

    fn rebuild_order(&mut self, index: usize) {
        self.order = Arc::new(
            self.paths
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (i == index || self.group.includes(kind(p))).then_some(i))
                .collect(),
        );
    }

    pub(super) fn position(&self) -> Option<(usize, usize)> {
        Some((self.order.binary_search(&self.current?).ok()?, self.order.len()))
    }
    pub(super) fn is_playlist(&self) -> bool {
        self.group == Group::Playlist
    }

    pub(super) fn end(&self, last: bool) -> Option<usize> {
        if last { self.order.last() } else { self.order.first() }.copied()
    }

    pub(super) fn neighbor(&self, forward: bool) -> Option<usize> {
        let (i, _) = self.position()?;
        self.order.get(if forward { i + 1 } else { i.checked_sub(1)? }).copied()
    }
    pub(super) fn advance(&mut self, index: usize) {
        self.current = Some(index);
        self.selected = index;
    }

    pub(super) fn remove(&mut self, index: usize) -> Vec<usize> {
        let path = &self.paths[index];
        let removed: Vec<_> = self
            .paths
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p == path).then_some(i))
            .collect();
        let remaining = |i: usize| i - removed.partition_point(|old| *old < i);
        let next = self.current.and_then(|i| {
            if self.paths[i] != *path {
                return Some(i);
            }
            self.order
                .iter()
                .copied()
                .find(|&j| j > i && self.paths[j] != *path)
                .or_else(|| {
                    self.order
                        .iter()
                        .rev()
                        .copied()
                        .find(|&j| j < i && self.paths[j] != *path)
                })
        });
        self.order = Arc::new(
            self.order
                .iter()
                .copied()
                .filter(|&i| self.paths[i] != *path)
                .map(remaining)
                .collect(),
        );
        self.current = next.map(remaining);
        self.selected = remaining(index).min((self.paths.len() - removed.len()).saturating_sub(1));
        let path = path.clone();
        Arc::make_mut(&mut self.paths).retain(|p| *p != path);
        removed
    }

    pub(super) fn restore(&mut self, indices: &[usize], path: PathBuf) {
        for &index in indices {
            Arc::make_mut(&mut self.paths).insert(index, path.clone());
            if let Some(current) = &mut self.current
                && *current >= index
            {
                *current += 1;
            }
        }
        self.selected = indices[0];
        if let Some(current) = self.current {
            self.rebuild_order(current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn deleting_and_restoring_repeated_playlist_entries_preserves_every_slot(
            names in prop::collection::vec(0u8..8, 2..80), current in any::<usize>(), selected in any::<usize>()
        ) {
            let current = current % names.len();
            let selected = selected % names.len();
            let paths = names.iter().map(|name| PathBuf::from(format!("draft-{name}.png"))).collect();
            let mut collection = Collection::open(paths).unwrap();
            collection.advance(current);
            let before = collection.paths.clone();
            let deleted = &before[selected];
            let remaining: Vec<_> = before.iter().filter(|path| *path != deleted).cloned().collect();
            let next = (current..before.len()).chain((0..current).rev()).find(|&i| before[i] != *deleted);
            let removed = collection.remove(selected);
            prop_assert_eq!(collection.paths.as_ref(), &remaining);
            prop_assert_eq!(collection.current.map(|i| &collection.paths[i]), next.map(|i| &before[i]));
            prop_assert!(collection.selected < remaining.len().max(1));
            collection.restore(&removed, deleted.clone());
            prop_assert_eq!(collection.paths.as_ref(), before.as_ref());
            prop_assert_eq!(collection.current, next);
            prop_assert_eq!(collection.paths[collection.selected].as_path(), deleted.as_path());
        }
    }

    #[test]
    fn sibling_discovery_is_sorted_and_skips_directories_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["z.png", "a.JPG", "note.txt", "middle.tiff"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        fs::create_dir(dir.path().join("folder.png")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.path().join("pipe.png")).unwrap();
        let paths = Collection::open(vec![dir.path().join("z.png")]).unwrap().paths;
        assert_eq!(
            paths
                .iter()
                .map(|p| p.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["a.JPG", "middle.tiff", "z.png"]
        );
    }

    #[test]
    fn opening_and_grid_previews_agree_on_media_files() {
        for (formats, expected) in [
            (
                "mp4 f4v lrf lrv mov qt moov qtvr mkv avi divx avf webm m4v mpeg mpg mpe vob vdr ogv 3gp 3gpp mts m2ts m2t wmv ts",
                Kind::Video,
            ),
            (
                "mp3 mp2 mpga flac wav ogg oga opus aac adts m4a f4a aif aiff wma mka weba spx 3ga",
                Kind::Audio,
            ),
        ] {
            for ext in formats.split_whitespace() {
                let path = PathBuf::from(format!("movie.{}", ext.to_ascii_uppercase()));
                assert_eq!(kind(&path), expected, "{ext}");
                assert!(crate::media::is_media(&path), "{ext}");
            }
        }
    }

    #[test]
    fn every_sibling_pair_follows_the_opening_category() {
        use Kind::*;
        for audio in [true, false] {
            for (origin, expected) in [
                (Photo, &[Photo, Video][..]),
                (Video, if audio { &[Video, Audio] } else { &[Photo, Video] }),
                (Audio, &[Audio, Video]),
                (Pdf, &[Pdf]),
                (Other, &[]),
            ] {
                for target in [Photo, Video, Audio, Pdf, Other] {
                    assert_eq!(
                        Group::for_file(origin, audio).includes(target),
                        expected.contains(&target)
                    );
                }
            }
        }
    }

    #[test]
    fn playlists_keep_repeated_arguments_and_undo_in_place() {
        let paths = vec!["z.png", "a.pdf", "z.png", "b.jpg"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let mut collection = Collection::open(paths).unwrap();
        let before = collection.paths.clone();
        collection.advance(2);
        let indices = collection.remove(2);
        assert_eq!(collection.current, Some(1));
        assert!(collection.paths[1].ends_with("b.jpg"));
        collection.restore(&indices, before[0].clone());
        assert_eq!(collection.paths, before);
        assert_eq!(collection.current, Some(3));
    }

    #[test]
    fn camera_video_keeps_the_camera_order_when_music_is_also_present() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.jpg", "b.MOV", "c.png", "song.flac", "report.pdf"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        let mut c = Collection::open(vec![dir.path().join("a.jpg")]).unwrap();
        c.advance(c.neighbor(true).unwrap());
        assert_eq!(c.neighbor(true), Some(2));
        let saved = c.paths[2].clone();
        let removed = c.remove(2);
        c.restore(&removed, saved);
        assert_eq!(c.neighbor(true), Some(2));
        c.select(1);
        assert!(c.paths[c.neighbor(true).unwrap()].ends_with("song.flac"));
        assert_eq!(c.neighbor(false), None);
    }

    #[test]
    fn music_skips_album_art_and_documents_in_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["01.flac", "02.mp3", "Cover.jpg", "Lyrics.pdf", "Video.mp4", "back.png"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        for start in ["02.mp3", "Video.mp4"] {
            let mut c = Collection::open(vec![dir.path().join(start)]).unwrap();
            let first = c.end(false).unwrap();
            c.advance(first);
            assert_eq!(c.position(), Some((0, 3)));
            assert!(c.paths[first].ends_with("01.flac"));
            let middle = c.neighbor(true).unwrap();
            assert!(c.paths[middle].ends_with("02.mp3"));
            c.advance(middle);
            let last = c.neighbor(true).unwrap();
            assert!(c.paths[last].ends_with("Video.mp4"));
            c.advance(last);
            assert_eq!(c.neighbor(false), Some(middle));
            assert_eq!(c.neighbor(true), None);
        }
    }
}
