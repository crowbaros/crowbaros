use crowbar_protocol::lever::enclosing_part;
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Folder {
    pub(crate) path: String,
    pub(crate) identity: String,
}

impl Folder {
    pub(crate) fn is(&self, path: &str, identity: &str) -> bool {
        self.path == path && self.identity == identity
    }
}

pub(crate) fn open_unfollowed(path: &Path) -> io::Result<File> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC;
    Ok(open(path, flags, Mode::empty())?.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FolderFingerprint(pub(crate) [u8; 32]);

impl FolderFingerprint {
    pub(crate) fn checked(folders: &[Folder]) -> Self {
        let mut hash = Sha256::new();
        for (index, folder) in folders.iter().enumerate() {
            let identity = match index {
                0 => &folder.identity,
                _ => enclosing_part(&folder.identity),
            };
            hash.update(&folder.path);
            hash.update([0]);
            hash.update(identity);
            hash.update([0]);
        }
        Self(hash.finalize().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    struct Place {
        mounted: Option<u64>,
        inode: u64,
    }

    impl Place {
        fn folder(self, path: &str, mount: u64) -> Folder {
            let device = self.mounted.map_or(2050, |filesystem| mount + filesystem);
            let filesystem = self
                .mounted
                .map_or_else(|| device.to_string(), |filesystem| format!("fs-{filesystem:016x}"));
            Folder {
                path: path.into(),
                identity: format!("{filesystem}:{}:9", self.inode),
            }
        }

        fn restored(self, now: Self) -> bool {
            self.inode == now.inode && self.mounted.is_some() == now.mounted.is_some()
        }
    }

    fn chains() -> Vec<[Place; 2]> {
        let mut chains = Vec::new();
        let places = [None, Some(10), Some(20)]
            .into_iter()
            .flat_map(|mounted| [5, 6].map(|inode| Place { mounted, inode }));
        for working in places.clone() {
            chains.extend(places.clone().map(|enclosing| [working, enclosing]));
        }
        chains
    }

    fn folders(chain: [Place; 2], mount: u64) -> [Folder; 2] {
        [chain[0].folder("/work/Book", mount), chain[1].folder("/work", mount)]
    }

    #[test]
    fn a_fingerprint_holds_the_same_folders_after_any_mount_and_inside_a_restored_snapshot() {
        for saved in chains() {
            let before = folders(saved, 41);
            let kept = FolderFingerprint::checked(&before);
            for now in chains() {
                for mount in [41, 42] {
                    let expected = saved[0] == now[0] && saved[1].restored(now[1]);
                    assert_eq!(kept == FolderFingerprint::checked(&folders(now, mount)), expected);
                }
            }
        }
    }
}
