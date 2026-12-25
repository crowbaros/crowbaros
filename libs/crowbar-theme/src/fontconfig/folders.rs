// SPDX-License-Identifier: MIT

use super::PERSONAL_FONTS;
use crowbar_fs::dir_watcher::{ChangeSource, DirWatcher, SnapshotWatcher, Target};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_CREATE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;
const MOST_FOLDERS: usize = 256;
const MOST_FILES: usize = 16_384;
const DEEPEST: usize = 4;

/// Follows the folders that fonts are installed in, the person's and the system's.
pub struct FontFolders {
    files: DirWatcher,
    roots: Vec<PathBuf>,
    version: u64,
}

impl FontFolders {
    pub fn for_person(home: &Path) -> io::Result<Self> {
        Self::in_places(vec![
            home.join(PERSONAL_FONTS),
            home.join(".fonts"),
            "/usr/local/share/fonts".into(),
            "/usr/share/fonts".into(),
        ])
    }

    fn in_places(roots: Vec<PathBuf>) -> io::Result<Self> {
        let (files, _) = DirWatcher::replacing(Vec::new(), MASK)?;
        let mut folders = Self {
            files,
            roots,
            version: 0,
        };
        folders.version = folders.look();
        Ok(folders)
    }

    /// A number that changes when a font file or a folder of them does.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn look(&mut self) -> u64 {
        let mut folders: Vec<_> = self.roots.iter().map(|root| (root.clone(), 0)).collect();
        let targets = |folders: &[(PathBuf, usize)]| {
            let target = |(dir, _): &(PathBuf, usize)| Target {
                dir: dir.clone(),
                filenames: Vec::new(),
            };
            folders.iter().map(target).collect()
        };
        let mut seen = Vec::new();
        let mut next = 0;
        while let Some((folder, depth)) = folders.get(next).cloned() {
            next += 1;
            let Ok(entries) = folder.read_dir() else { continue };
            if let Ok(meta) = folder.metadata() {
                seen.push((folder, meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()));
            }
            for entry in entries.flatten().take(MOST_FILES.saturating_sub(seen.len())) {
                let Ok(meta) = entry.path().metadata() else { continue };
                if !meta.is_dir() {
                    seen.push((entry.path(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()));
                } else if depth < DEEPEST && folders.len() < MOST_FOLDERS {
                    folders.push((entry.path(), depth + 1));
                }
            }
        }
        self.files.replace_targets(targets(&folders));
        seen.sort_unstable();
        let mut hasher = DefaultHasher::new();
        seen.hash(&mut hasher);
        hasher.finish()
    }
}

impl AsFd for FontFolders {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.files.as_fd()
    }
}

impl ChangeSource for FontFolders {
    fn drain_changed(&mut self) -> io::Result<bool> {
        Ok(self.files.drain().changed)
    }
}

impl SnapshotWatcher for FontFolders {
    type Snapshot = u64;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        self
    }

    fn capture_if_changed(&mut self) -> Option<u64> {
        let version = self.look();
        (std::mem::replace(&mut self.version, version) != version).then_some(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, UNIX_EPOCH},
    };

    #[test]
    fn a_font_that_comes_changes_or_goes_at_any_depth_is_noticed_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("share/fonts");
        let mut folders = FontFolders::in_places(vec![root.clone(), dir.path().join("none")]).unwrap();
        let mut changed = |wait: u64| folders.wait_for_change(Duration::from_millis(wait)).unwrap();
        fs::write(dir.path().join("elsewhere.ttf"), "a").unwrap();
        assert_eq!(changed(150), None);
        let mut seen = vec![0];
        let mut expect = |act: &dyn Fn()| {
            act();
            let version = changed(3000).unwrap_or_else(|| panic!("a change after {}", seen.len()));
            assert!(!seen.contains(&version));
            seen.push(version);
            assert_eq!(changed(100), None);
        };
        expect(&|| fs::create_dir_all(root.join("pack")).unwrap());
        expect(&|| fs::write(root.join("pack/a.ttf"), "a").unwrap());
        expect(&|| fs::write(root.join("pack/a.ttf"), "other").unwrap());
        expect(&|| {
            fs::create_dir(dir.path().join("ready")).unwrap();
            fs::write(dir.path().join("ready/b.ttf"), "b").unwrap();
            fs::rename(dir.path().join("ready"), root.join("whole")).unwrap();
        });
        expect(&|| fs::remove_file(root.join("whole/b.ttf")).unwrap());
        expect(&|| {
            let then = fs::FileTimes::new().set_accessed(UNIX_EPOCH).set_modified(UNIX_EPOCH);
            fs::File::open(&root).unwrap().set_times(then).unwrap();
        });
    }
}
