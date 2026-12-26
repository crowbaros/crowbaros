// SPDX-License-Identifier: MIT
use crowbar_fs::{ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use crowbar_protocol::lever::EvidenceSource;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, openat, statat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

const ENTRIES: u32 = 16384;
const DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Observation {
    pub(crate) at: i64,
    pub(crate) revision: Option<String>,
    folder: Option<(u32, String)>,
    settings: Option<String>,
}

fn project_root<'a>(cwd: &'a Path, home: Option<&Path>) -> Option<&'a Path> {
    cwd.strip_prefix("/")
        .ok()
        .filter(|p| !p.as_os_str().is_empty() && Some(cwd) != home)
}

impl Observation {
    pub(crate) fn take(cwd: &Path, settings: Option<&Path>, at: i64) -> Self {
        let mut observation = Self {
            at,
            revision: None,
            folder: None,
            settings: settings.and_then(settings_stamp),
        };
        if let Some(path) = project_root(cwd, std::env::var_os("HOME").as_deref().map(Path::new))
            && let Ok(dir) = open_dir_beneath_nofollow(Path::new("/"), path)
            && let Ok(meta) = dir.metadata()
            && meta.uid() == crate::sys::current_uid()
            && meta.mode() & 0o002 == 0
        {
            observation.revision = revision(path);
            let mut tree = Tree {
                digest: Sha256::new(),
                entries: 0,
                until: Instant::now() + Duration::from_millis(250),
            };
            if tree.visit(dir.as_fd(), DEPTH).is_some() {
                observation.folder = Some((tree.entries, format!("{:x}", tree.digest.finalize())));
            }
        }
        observation
    }

    pub(crate) fn compare(self, current: Option<&Self>, access: String) -> EvidenceSource {
        EvidenceSource {
            observed: self.at,
            access,
            revision: self.revision,
            entries: self.folder.as_ref().map(|(n, _)| *n),
            folder_changed: self
                .folder
                .as_ref()
                .zip(current.and_then(|c| c.folder.as_ref()))
                .map(|(a, b)| a != b),
            settings_changed: self
                .settings
                .as_ref()
                .zip(current.and_then(|c| c.settings.as_ref()))
                .map(|(a, b)| a != b),
        }
    }
}

fn settings_stamp(path: &Path) -> Option<String> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Some(format!(
            "{}-{}-{}-{}-{}",
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec(),
            m.len()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("missing".into()),
        _ => None,
    }
}

fn git_text(path: &Path, limit: u64) -> Result<String, ReadError> {
    let (file, meta) = open_regular_beneath_nofollow(Path::new("/"), path, Some(limit))?;
    if meta.nlink() != 1 || meta.uid() != crate::sys::current_uid() {
        return Err(ReadError::NotRegularFile);
    }
    let mut text = String::new();
    let len = file.take(limit + 1).read_to_string(&mut text).map_err(ReadError::Io)?;
    if len as u64 != meta.len() {
        return Err(ReadError::NotRegularFile);
    }
    Ok(text)
}

fn object_id(text: &str) -> Option<String> {
    let id = text.trim_end();
    (matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

fn revision(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head = git_text(&git.join("HEAD"), 1024).ok()?;
    let Some(reference) = head.trim_end().strip_prefix("ref: ") else {
        return object_id(&head);
    };
    if !reference.starts_with("refs/heads/") || reference.split('/').any(|s| s.is_empty() || s.starts_with('.')) {
        return None;
    }
    match git_text(&git.join(reference), 128) {
        Ok(text) => object_id(&text),
        Err(ReadError::NotFound(_)) => git_text(&git.join("packed-refs"), 1024 * 1024)
            .ok()?
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find_map(|(id, name)| (reference == name).then(|| object_id(id)).flatten()),
        _ => None,
    }
}

struct Tree {
    digest: Sha256,
    entries: u32,
    until: Instant,
}

impl Tree {
    fn visit(&mut self, dir: BorrowedFd<'_>, depth: usize) -> Option<()> {
        let parent = fstat(dir).ok()?;
        self.digest.update(parent.st_dev.to_le_bytes());
        self.digest.update(parent.st_ino.to_le_bytes());
        let mut names = Vec::new();
        for entry in Dir::read_from(dir).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b".." | b".git") {
                continue;
            }
            if self.entries == ENTRIES || Instant::now() >= self.until {
                return None;
            }
            self.entries += 1;
            names.push(name.to_owned());
        }
        names.sort_unstable();
        for name in names {
            if Instant::now() >= self.until {
                return None;
            }
            let stat = statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
            if stat.st_dev != parent.st_dev {
                return None;
            }
            self.digest.update(name.as_bytes_with_nul());
            self.digest.update(stat.st_ino.to_le_bytes());
            self.digest.update(stat.st_mode.to_le_bytes());
            self.digest.update(stat.st_size.to_le_bytes());
            self.digest.update(stat.st_ctime.to_le_bytes());
            self.digest.update(stat.st_ctime_nsec.to_le_bytes());
            self.digest.update(stat.st_mtime.to_le_bytes());
            self.digest.update(stat.st_mtime_nsec.to_le_bytes());
            if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                let child = openat(
                    dir,
                    &name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .ok()?;
                let opened = fstat(&child).ok()?;
                if opened.st_ino != stat.st_ino || opened.st_dev != stat.st_dev {
                    return None;
                }
                self.visit(child.as_fd(), depth.checked_sub(1)?)?;
            }
        }
        self.digest.update([0]);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lever-observe-{}", crate::sys::random_hex(8)));
        fs::create_dir(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn task_evidence_excludes_home_with_or_without_a_trailing_separator() {
        let home = Path::new("/home/crowbar/");
        assert!(project_root(Path::new("/home/crowbar"), Some(home)).is_none());
        assert!(project_root(home, Some(Path::new("/home/crowbar"))).is_none());
        assert!(project_root(Path::new("/"), Some(home)).is_none());
        assert_eq!(
            project_root(Path::new("/home/crowbar/work"), Some(home)),
            Some(Path::new("home/crowbar/work"))
        );
    }

    #[test]
    fn a_mutable_folder_and_settings_are_compared_without_reading_or_keeping_their_text() {
        let outer = folder();
        let root = outer.join("work");
        fs::create_dir_all(root.join("src")).unwrap();
        let file = root.join("src/source");
        let other = outer.join("settings");
        fs::write(&file, "original").unwrap();
        fs::write(&other, "outside").unwrap();
        symlink(&other, root.join("linked")).unwrap();
        let observe = || Observation::take(&root, Some(&other), 78);
        let old = observe();
        assert_eq!(old.revision, None);
        assert_eq!(old.folder.as_ref().unwrap().0, 3);
        let saved = serde_json::to_string(&old).unwrap();
        for private in ["original", "source", "src", "outside", "linked"] {
            assert!(!saved.contains(private));
        }
        fs::write(&other, "changed setting").unwrap();
        let result = old.compare(Some(&observe()), "read-only".into());
        assert_eq!(result.folder_changed, Some(false));
        assert_eq!(result.settings_changed, Some(true));
        let old = observe();
        fs::write(&file, "a different value").unwrap();
        let result = old.compare(Some(&observe()), "read-only".into());
        assert_eq!(result.folder_changed, Some(true));
        assert_eq!(result.settings_changed, Some(false));
        let old = observe();
        fs::remove_dir_all(&outer).unwrap();
        assert_eq!(old.compare(Some(&observe()), "read-only".into()).folder_changed, None);
    }

    #[test]
    fn git_ids_must_be_bounded_local_and_reachable_without_a_link() {
        let outer = folder();
        let root = outer.join("work");
        let git = root.join(".git");
        fs::create_dir_all(git.join("refs/heads")).unwrap();
        let head = git.join("HEAD");
        let branch = git.join("refs/heads/main");
        let revision = || Observation::take(&root, None, 8).revision;
        let id = "0a".repeat(20);
        fs::write(&head, format!("{id}\n")).unwrap();
        assert_eq!(revision(), Some(id.clone()));
        fs::write(&head, "ref: refs/heads/main\n").unwrap();
        assert_eq!(revision(), None);
        fs::write(git.join("packed-refs"), format!("{id} refs/heads/main\n")).unwrap();
        assert_eq!(revision(), Some(id.clone()));
        let other = "2d".repeat(32);
        fs::write(&branch, &other).unwrap();
        assert_eq!(revision(), Some(other));
        fs::write(&branch, "unexpected text").unwrap();
        assert_eq!(revision(), None);
        fs::remove_file(&branch).unwrap();
        fs::write(outer.join("external"), &id).unwrap();
        symlink(outer.join("external"), &branch).unwrap();
        assert_eq!(revision(), None);
        fs::write(&head, "ref: refs/heads/../../../../external").unwrap();
        assert_eq!(revision(), None);
        fs::remove_file(&head).unwrap();
        fs::hard_link(outer.join("external"), &head).unwrap();
        assert_eq!(revision(), None);
        fs::remove_dir_all(outer).unwrap();
    }

    #[test]
    fn an_incomplete_walk_never_reports_a_match() {
        let root = folder();
        let mut inner = root.clone();
        for _ in 0..=DEPTH {
            inner.push("inner");
            fs::create_dir(&inner).unwrap();
        }
        let observe = || Observation::take(&root, None, 12);
        let source = observe().compare(Some(&observe()), "read-only".into());
        assert!(source.entries.is_none() && source.folder_changed.is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
