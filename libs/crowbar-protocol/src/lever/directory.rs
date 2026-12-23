use rustix::fs::{Mode, OFlags, fstatvfs, major, open};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;

const NAMED: &str = "fs-";

/// Which folder a path led to: its filesystem, inode and, where the filesystem
/// keeps one, creation time. The text is saved and sent as it is. Compare a
/// saved one with [`same_folder`].
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DirectoryIdentity(pub String);

impl DirectoryIdentity {
    /// Identifies the folder at `path`. A link there is not followed.
    pub fn at(path: &Path) -> io::Result<Self> {
        let folder = open(path, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?;
        Self::of(&File::from(folder))
    }

    /// Identifies an open folder.
    pub fn of(folder: &File) -> io::Result<Self> {
        let metadata = folder.metadata()?;
        if !metadata.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let device = metadata.dev();
        let filesystem = if anonymous(device) { fstatvfs(folder)?.f_fsid } else { 0 };
        Ok(Self(directory_identity(
            device,
            filesystem,
            metadata.ino(),
            metadata.created().ok(),
        )))
    }

    /// Whether both name one folder, as [`same_folder`] decides.
    pub fn same_folder(&self, other: &Self) -> bool {
        same_folder(&self.0, &other.0)
    }
}

impl<'de> Deserialize<'de> for DirectoryIdentity {
    fn deserialize<D: Deserializer<'de>>(value: D) -> Result<Self, D::Error> {
        let identity = String::deserialize(value)?;
        if identity.is_empty() {
            return Err(serde::de::Error::custom("Missing folder identity."));
        }
        Ok(Self(identity))
    }
}

impl fmt::Debug for DirectoryIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DirectoryIdentity")
    }
}

/// The part of a [`DirectoryIdentity`] text that says nothing of the filesystem.
/// Two texts that [`same_folder`] matches share it.
pub fn folder_part(identity: &str) -> &str {
    identity.split_once(':').map_or(identity, |(_, folder)| folder)
}

/// The part of a [`DirectoryIdentity`] text that stays the same for a folder
/// that encloses another when a system snapshot is restored, which gives the
/// same folders another filesystem ID. The whole text where it names a device,
/// has no creation time or is in a form this version doesn't know.
pub fn enclosing_part(identity: &str) -> &str {
    match identity.split_once(':') {
        Some((place, folder)) if names_filesystem(place) && has_creation_time(folder) => &identity[place.len()..],
        _ => identity,
    }
}

/// Whether two [`DirectoryIdentity`] texts name one folder.
///
/// Equal texts do. A text that names an anonymous device, which the kernel
/// numbers anew at each mount, also matches one that names its filesystem when
/// the inode and creation time agree. Without a creation time, or in a form
/// this version doesn't know, only equal texts match.
pub fn same_folder(saved: &str, current: &str) -> bool {
    if saved == current {
        return true;
    }
    let (Some((saved, folder)), Some((current, other))) = (saved.split_once(':'), current.split_once(':')) else {
        return false;
    };
    folder == other && has_creation_time(folder) && (renamed(saved, current) || renamed(current, saved))
}

fn renamed(device: &str, filesystem: &str) -> bool {
    names_filesystem(filesystem) && device_or_inode(device).is_some_and(anonymous)
}

fn names_filesystem(place: &str) -> bool {
    place.strip_prefix(NAMED).is_some_and(|id| {
        u64::from_str_radix(id, 16).is_ok_and(|filesystem| filesystem != 0 && format!("{filesystem:016x}") == id)
    })
}

fn has_creation_time(folder: &str) -> bool {
    folder
        .split_once(':')
        .is_some_and(|(inode, created)| device_or_inode(inode).is_some() && number(created).is_some())
}

fn number(text: &str) -> Option<u128> {
    text.parse()
        .ok()
        .filter(|number: &u128| *number != 0 && number.to_string() == text)
}

fn device_or_inode(text: &str) -> Option<u64> {
    number(text)?.try_into().ok()
}

fn anonymous(device: u64) -> bool {
    major(device) == 0
}

fn directory_identity(device: u64, filesystem: u64, inode: u64, created: Option<SystemTime>) -> String {
    let place = if anonymous(device) && filesystem != 0 {
        format!("{NAMED}{filesystem:016x}")
    } else {
        device.to_string()
    };
    match created.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()) {
        Some(time) => format!("{place}:{inode}:{}", time.as_nanos()),
        None => format!("{place}:{inode}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rustix::fs::makedev;
    use std::time::Duration;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Place {
        device: u64,
        filesystem: u64,
        inode: u64,
        created: Option<u64>,
    }

    impl Place {
        fn text(self) -> String {
            let created = self.created.map(|n| SystemTime::UNIX_EPOCH + Duration::from_nanos(n));
            directory_identity(self.device, self.filesystem, self.inode, created)
        }

        fn earlier_text(self) -> String {
            Self { filesystem: 0, ..self }.text()
        }

        fn named(self) -> bool {
            major(self.device) == 0 && self.filesystem != 0
        }
    }

    fn device() -> impl Strategy<Value = u64> {
        (prop_oneof![Just(0), Just(8), Just(259)], 1..3_u32).prop_map(|(major, minor)| makedev(major, minor))
    }

    fn place() -> impl Strategy<Value = Place> {
        (device(), 0..3_u64, 1..3_u64, proptest::option::of(0..3_u64)).prop_map(
            |(device, filesystem, inode, created)| Place {
                device,
                filesystem,
                inode,
                created,
            },
        )
    }

    proptest! {
        #[test]
        fn a_folder_keeps_its_identity_when_only_its_anonymous_device_number_changes(
            place in place(), minor in 1..1000_u32,
        ) {
            let place = Place { device: makedev(0, 1), ..place };
            let mounted_again = Place { device: makedev(0, minor), ..place };
            let timed = place.created.is_some_and(|n| n != 0);
            prop_assert_eq!(
                same_folder(&place.text(), &mounted_again.text()),
                place.filesystem != 0 || minor == 1
            );
            prop_assert_eq!(
                same_folder(&place.earlier_text(), &mounted_again.text()),
                place.filesystem != 0 && timed || place.filesystem == 0 && minor == 1
            );
        }

        #[test]
        fn another_folder_or_filesystem_never_matches_a_saved_identity(a in place(), b in place()) {
            let one_filesystem = if a.named() || b.named() {
                a.named() && b.named() && a.filesystem == b.filesystem
            } else {
                a.device == b.device
            };
            let alike = a.inode == b.inode && a.created == b.created;
            prop_assert_eq!(a.text() == b.text(), one_filesystem && alike);
            if a.named() == b.named() {
                prop_assert_eq!(same_folder(&a.text(), &b.text()), one_filesystem && alike);
            }
        }

        #[test]
        fn an_earlier_identity_matches_only_the_same_inode_and_creation_time_on_a_mounted_filesystem(
            saved in place(), current in place(),
        ) {
            let alike = saved.inode == current.inode && saved.created == current.created;
            let expected = alike && if current.named() {
                major(saved.device) == 0 && current.created.is_some_and(|n| n != 0)
            } else {
                saved.device == current.device
            };
            prop_assert_eq!(same_folder(&saved.earlier_text(), &current.text()), expected);
            prop_assert_eq!(same_folder(&current.text(), &saved.earlier_text()), expected);
            if expected {
                prop_assert!(folder_part(&saved.earlier_text()) == folder_part(&current.text()));
            }
        }

        #[test]
        fn an_unknown_form_matches_only_itself(text in "(fs-|v9-)?[0-9a-z:-]{0,16}", place in place()) {
            prop_assert!(same_folder(&text, &text));
            let longer = format!("{}:{text}", place.text());
            prop_assert!(!same_folder(&longer, &place.text()));
            let unknown = format!("v9-{}", place.text());
            prop_assert!(!same_folder(&unknown, &place.text()));
        }

        #[test]
        fn a_malformed_text_matches_only_itself(
            place in prop_oneof![
                "fs-[0-9a-f]{0,15}", "fs-[0-9a-f]{17,20}", "fs-0{16}", "fs-[0-9a-f]{15}[A-F]", "fs-[+][0-9a-f]{15}",
                "fs-v2-[0-9a-f]{0,16}", "[+-][1-9]{1,3}", "0[0-9]{0,3}", "[1-9]{1,2} ", "[1-9]{40}", "",
            ],
            number in prop_oneof!["[+-][1-9]{1,3}", "0[0-9]{0,3}", "[1-9]{1,2}[ :x][0-9]{0,2}", "[1-9]{40}", ""],
        ) {
            let malformed = format!("{place}:8:9");
            prop_assert_eq!(enclosing_part(&malformed), &malformed);
            for known in ["45:8:9", "2050:8:9", "fs-0000000000000007:8:9"] {
                prop_assert!(!same_folder(&malformed, known));
            }
            for folder in [format!("8:{number}"), format!("{number}:9")] {
                let named = format!("fs-0000000000000007:{folder}");
                let device = format!("45:{folder}");
                prop_assert!(!same_folder(&device, &named));
                prop_assert_eq!(enclosing_part(&named), &named);
            }
        }

        #[test]
        fn an_inode_no_filesystem_can_have_matches_only_itself(
            inode in prop_oneof![1..=u128::from(u64::MAX), u128::from(u64::MAX) + 1..=u128::MAX],
        ) {
            let known = u64::try_from(inode).is_ok();
            let named = format!("fs-0000000000000007:{inode}:9");
            prop_assert_eq!(same_folder(&format!("45:{inode}:9"), &named), known);
            prop_assert_eq!(enclosing_part(&named) != named, known);
        }

        #[test]
        fn an_enclosing_folder_keeps_its_part_exactly_when_only_its_filesystem_id_changes(
            a in place(), b in place(),
        ) {
            let alike = a.inode == b.inode && a.created == b.created;
            let restored = a.named() && b.named() && a.created.is_some_and(|n| n != 0);
            prop_assert_eq!(
                enclosing_part(&a.text()) == enclosing_part(&b.text()),
                a.text() == b.text() || restored && alike
            );
        }
    }

    #[test]
    fn an_enclosing_folder_with_a_creation_time_never_shares_its_part_with_one_without() {
        assert_ne!(enclosing_part("fs-0000000000000001:2:2"), enclosing_part("2:2"));
    }

    #[test]
    fn a_recycled_directory_inode_with_a_new_creation_time_has_another_identity() {
        let disk = makedev(8, 2);
        let mounted = makedev(0, 45);
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        let second = first + Duration::from_nanos(1);
        for (filesystem, device, place) in [
            (7, disk, "2050"),
            (7, mounted, "fs-0000000000000007"),
            (0, mounted, "45"),
        ] {
            let text = |created| directory_identity(device, filesystem, 8, created);
            assert_eq!(text(Some(first)), format!("{place}:8:1000000000"));
            assert_eq!(text(Some(second)), format!("{place}:8:1000000001"));
            assert_eq!(text(None), format!("{place}:8"));
            assert!(!same_folder(&text(Some(first)), &text(Some(second))));
            assert!(!same_folder(&text(None), &text(Some(first))));
        }
    }

    #[test]
    fn a_folder_is_identified_in_place_and_a_link_or_a_file_is_refused() {
        let dir = std::env::temp_dir().join(format!("crowbar-directory-{}", std::process::id()));
        let folder = dir.join("Book");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(dir.join("text"), "").unwrap();
        std::os::unix::fs::symlink(&folder, dir.join("alias")).unwrap();
        let identity = DirectoryIdentity::at(&folder).unwrap();
        assert!(identity == DirectoryIdentity::of(&File::open(&folder).unwrap()).unwrap());
        assert!(!identity.same_folder(&DirectoryIdentity::at(&dir).unwrap()));
        for path in ["alias", "text"] {
            let refused = DirectoryIdentity::at(&dir.join(path)).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::NotADirectory);
        }
        assert_eq!(
            DirectoryIdentity::at(&dir.join("gone")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
