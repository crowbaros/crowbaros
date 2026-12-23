use crowbar_protocol::lever::{folder_part, same_folder};
use sha2::{Digest, Sha256};
use std::borrow::Cow;

const CURRENT_FORM: u8 = 1;

#[derive(Clone, Debug)]
pub(crate) struct Folder {
    pub(crate) path: String,
    pub(crate) identity: String,
    pub(crate) device: Option<u64>,
}

impl PartialEq for Folder {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.identity == other.identity
    }
}

impl Eq for Folder {}

impl Folder {
    pub(crate) fn is(&self, path: &str, identity: &str) -> bool {
        self.path == path && same_folder(&self.identity, identity)
    }
}

fn digest<'a>(folders: &'a [Folder], identity: impl Fn(&'a Folder) -> Cow<'a, str>) -> [u8; 32] {
    let mut hash = Sha256::new();
    for folder in folders {
        hash.update(&folder.path);
        hash.update([0]);
        hash.update(identity(folder).as_bytes());
        hash.update([0]);
    }
    hash.finalize().into()
}

#[derive(Clone, Copy)]
pub(crate) struct FolderFingerprint {
    current: [u8; 32],
    earlier: [u8; 32],
}

impl PartialEq for FolderFingerprint {
    fn eq(&self, other: &Self) -> bool {
        self.current == other.current
    }
}

impl Eq for FolderFingerprint {}

impl FolderFingerprint {
    pub(crate) fn checked(folders: &[Folder]) -> Self {
        Self {
            current: digest(folders, |folder| Cow::Borrowed(&folder.identity)),
            earlier: digest(folders, |folder| match folder.device {
                Some(device) => Cow::Owned(format!("{device}:{}", folder_part(&folder.identity))),
                None => Cow::Borrowed(&folder.identity),
            }),
        }
    }

    pub(crate) fn saved(self) -> SavedFingerprint {
        SavedFingerprint {
            digest: self.current,
            earlier: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(into = "Vec<u8>", try_from = "Vec<u8>")]
pub(crate) struct SavedFingerprint {
    digest: [u8; 32],
    earlier: bool,
}

impl SavedFingerprint {
    pub(crate) fn matches(self, now: &FolderFingerprint, same_folder: impl FnOnce() -> bool) -> bool {
        if self.earlier {
            self.digest == now.earlier || now.current != now.earlier && same_folder()
        } else {
            self.digest == now.current
        }
    }

    pub(crate) fn current(self) -> Option<FolderFingerprint> {
        (!self.earlier).then_some(FolderFingerprint {
            current: self.digest,
            earlier: self.digest,
        })
    }
}

impl From<SavedFingerprint> for Vec<u8> {
    fn from(saved: SavedFingerprint) -> Self {
        let form = (!saved.earlier).then_some(CURRENT_FORM);
        form.into_iter().chain(saved.digest).collect()
    }
}

impl TryFrom<Vec<u8>> for SavedFingerprint {
    type Error = &'static str;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        let (digest, earlier) = match bytes.strip_prefix(&[CURRENT_FORM]) {
            Some(digest) if bytes.len() == 33 => (digest, false),
            _ => (bytes.as_slice(), true),
        };
        Ok(Self {
            digest: digest.try_into().map_err(|_| "unknown folder fingerprint")?,
            earlier,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SavedFolder {
    pub(crate) identity: String,
    pub(crate) fingerprint: SavedFingerprint,
}

impl SavedFolder {
    pub(crate) fn holds(&self, folders: &[Folder]) -> bool {
        self.fingerprint.matches(&FolderFingerprint::checked(folders), || {
            folders
                .first()
                .is_some_and(|folder| same_folder(&self.identity, &folder.identity))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    struct Place {
        mounted: bool,
        inode: u64,
    }

    impl Place {
        fn folder(self, path: &str, mount: u64) -> Folder {
            let device = if self.mounted { mount } else { 2050 };
            let filesystem = if self.mounted {
                "fs-00000000000000a1".to_owned()
            } else {
                device.to_string()
            };
            Folder {
                path: path.into(),
                identity: format!("{filesystem}:{}:9", self.inode),
                device: Some(device),
            }
        }
    }

    fn chains() -> Vec<[Place; 2]> {
        let mut chains = Vec::new();
        for bits in 0..16_u64 {
            let place = |bits: u64| Place {
                mounted: bits & 1 == 1,
                inode: 5 + (bits >> 1 & 1),
            };
            chains.push([place(bits), place(bits >> 2)]);
        }
        chains
    }

    fn folders(chain: [Place; 2], mount: u64) -> [Folder; 2] {
        [chain[0].folder("/work/Book", mount), chain[1].folder("/work", mount)]
    }

    fn earlier(folders: &[Folder]) -> SavedFolder {
        let form = |folder: &Folder| format!("{}:{}", folder.device.unwrap(), folder_part(&folder.identity));
        SavedFolder {
            identity: form(&folders[0]),
            fingerprint: SavedFingerprint {
                digest: digest(folders, |folder| Cow::Owned(form(folder))),
                earlier: true,
            },
        }
    }

    #[test]
    fn a_current_fingerprint_holds_exactly_the_same_folders_after_any_mount() {
        for saved in chains() {
            let before = folders(saved, 41);
            let kept = SavedFolder {
                identity: before[0].identity.clone(),
                fingerprint: FolderFingerprint::checked(&before).saved(),
            };
            for now in chains() {
                for mount in [41, 42] {
                    assert_eq!(kept.holds(&folders(now, mount)), saved == now);
                    assert_eq!(folders(now, mount) == before, saved == now);
                }
            }
        }
    }

    #[test]
    fn an_earlier_fingerprint_relies_on_the_working_folder_only_where_a_folder_changed_form() {
        for saved in chains() {
            let kept = earlier(&folders(saved, 41));
            for now in chains() {
                for mount in [41, 42] {
                    let changed_form = now.iter().any(|place| place.mounted);
                    let expected = if changed_form { saved[0] == now[0] } else { saved == now };
                    assert_eq!(kept.holds(&folders(now, mount)), expected);
                    let alone = kept
                        .fingerprint
                        .matches(&FolderFingerprint::checked(&folders(now, mount)), || false);
                    assert_eq!(alone, saved == now && (mount == 41 || !changed_form));
                }
            }
        }
    }

    #[test]
    fn a_saved_fingerprint_keeps_its_form_and_an_unknown_one_is_refused() {
        let checked = FolderFingerprint::checked(&folders(chains()[3], 41));
        for saved in [checked.saved(), earlier(&folders(chains()[3], 41)).fingerprint] {
            assert_eq!(SavedFingerprint::try_from(Vec::from(saved)), Ok(saved));
        }
        for unknown in [vec![], vec![1; 31], vec![2; 33], vec![1; 34]] {
            assert!(SavedFingerprint::try_from(unknown).is_err());
        }
    }
}
