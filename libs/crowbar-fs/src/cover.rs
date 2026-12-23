// SPDX-License-Identifier: MIT
//! Telling a place that is not there from one a sandbox's mount hides.

use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
use rustix::io::Errno;
use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

const MOUNTS: &str = "/proc/self/mountinfo";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mount {
    id: u64,
    whole_filesystem: bool,
    point: PathBuf,
    read_only: bool,
    kind: Vec<u8>,
}

/// Whether a sandbox hides `path` from this process behind a mount, so that
/// finding nothing there says nothing about what the person has.
///
/// A temporary filesystem of its own below `home` is a cover when it has
/// nothing on the way to `path`, whatever else it holds. It is one too, as is
/// any read-only mount, when it holds nothing but links and the places of other
/// mounts, or does not let this process list it. A folder that is only missing,
/// a read-only mount that holds files, a home on a mount of its own and an
/// empty folder mounted so that it keeps what is written to it are no cover.
/// Neither is a mount this process cannot read about.
pub fn is_covered(path: &Path, home: Option<&Path>) -> bool {
    let Some((nearest, id)) = nearest_place(path) else {
        return false;
    };
    let Ok(table) = fs::read(MOUNTS) else {
        return false;
    };
    let mounts = read_mounts(&table);
    let home = home.and_then(|home| home.canonicalize().ok());
    mounts.iter().rfind(|mount| mount.id == id).is_some_and(|mount| {
        let temporary = is_temporary_below(mount, home.as_deref());
        let holds_no_way_there =
            || nearest != path && nearest.canonicalize().is_ok_and(|nearest| nearest == mount.point);
        let shows_nothing = || shows_only_mounts(&mount.point, &mounts) && shows_only_mounts(nearest, &mounts);
        (temporary && holds_no_way_there()) || ((temporary || mount.read_only) && shows_nothing())
    })
}

fn nearest_place(path: &Path) -> Option<(&Path, u64)> {
    for place in path.ancestors() {
        match statx(CWD, place, AtFlags::empty(), StatxFlags::MNT_ID) {
            Ok(found) => {
                return StatxFlags::from_bits_retain(found.stx_mask)
                    .contains(StatxFlags::MNT_ID)
                    .then_some((place, found.stx_mnt_id));
            }
            Err(Errno::NOENT | Errno::NOTDIR | Errno::ACCESS) => {}
            Err(_) => return None,
        }
    }
    None
}

fn is_temporary_below(mount: &Mount, home: Option<&Path>) -> bool {
    let below_home = home.is_some_and(|home| mount.point != home && mount.point.starts_with(home));
    mount.kind == b"tmpfs" && mount.whole_filesystem && below_home
}

fn shows_only_mounts(folder: &Path, mounts: &[Mount]) -> bool {
    match fs::read_dir(folder) {
        Ok(mut entries) => entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_symlink())
                    || mounts.iter().any(|mount| mount.point.starts_with(entry.path()))
            })
        }),
        Err(error) => error.kind() == ErrorKind::PermissionDenied,
    }
}

fn read_mounts(table: &[u8]) -> Vec<Mount> {
    table.split(|byte| *byte == b'\n').filter_map(read_mount).collect()
}

fn read_mount(line: &[u8]) -> Option<Mount> {
    let read_only = |options: &[u8]| options.split(|byte| *byte == b',').any(|option| option == b"ro");
    let mut words = line.split(|byte| *byte == b' ');
    let id = std::str::from_utf8(words.next()?).ok()?.parse().ok()?;
    let root = words.nth(2)?;
    let point = unescape(words.next()?);
    let options = words.next()?;
    let mut filesystem = words.skip_while(|word| *word != b"-").skip(1);
    let kind = filesystem.next()?.to_vec();
    let shared = filesystem.nth(1).unwrap_or_default();
    Some(Mount {
        id,
        whole_filesystem: root == b"/",
        point: OsString::from_vec(point).into(),
        read_only: read_only(options) || read_only(shared),
        kind,
    })
}

fn unescape(word: &[u8]) -> Vec<u8> {
    let mut rest = word;
    let mut plain = Vec::with_capacity(word.len());
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let octal = (byte == b'\\')
            .then(|| after.split_at_checked(3))
            .flatten()
            .and_then(|(digits, after)| {
                let digits = std::str::from_utf8(digits).ok()?;
                Some((u8::from_str_radix(digits, 8).ok()?, after))
            });
        if let Some((escaped, after)) = octal {
            plain.push(escaped);
            rest = after;
        } else {
            plain.push(byte);
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::fmt::Write as _;
    use std::os::unix::{ffi::OsStrExt, fs::symlink};

    const HOME: &str = "/home/alex";

    const DESKTOP: &str = "\
24 1 0:22 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@
25 24 0:5 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw
31 24 0:26 / /tmp rw,nosuid,nodev shared:9 - tmpfs tmpfs rw,size=16G
40 24 0:22 /@home /home rw,relatime shared:20 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@home
";

    fn read(table: &str, id: u64) -> (bool, bool) {
        let mounts = read_mounts(table.as_bytes());
        let mount = mounts.iter().find(|mount| mount.id == id).unwrap();
        (mount.read_only, is_temporary_below(mount, Some(Path::new(HOME))))
    }

    #[test]
    fn a_mount_is_read_only_or_a_temporary_filesystem_of_its_own_below_the_home() {
        for (line, expected) in [
            (
                "90 40 0:71 / /home/alex/.config ro,nosuid - tmpfs tmpfs rw,mode=755",
                (true, true),
            ),
            (
                "90 40 0:71 / /home/alex/.config rw,nosuid - tmpfs tmpfs ro,size=0k",
                (true, true),
            ),
            (
                "90 40 0:26 /.sandbox1/deny0 /home/alex/.config ro - tmpfs tmpfs rw",
                (true, false),
            ),
            (
                "90 40 0:22 /empty /home/alex/.config ro master:3 propagate_from:2 - btrfs /dev/sda rw",
                (true, false),
            ),
            ("90 40 0:71 / /home/alex/.config rw - tmpfs tmpfs rw", (false, true)),
            (
                "90 40 0:26 /empty /home/alex/.config rw - tmpfs tmpfs rw",
                (false, false),
            ),
            (
                "90 40 8:2 / /home/alex/.config rw,relatime - ext4 /dev/sdb1 rw",
                (false, false),
            ),
            ("90 40 0:71 / /home/alex rw - tmpfs tmpfs rw", (false, false)),
            (
                "90 40 0:71 / /home/alexandra/.config rw - tmpfs tmpfs rw",
                (false, false),
            ),
            ("90 40 0:71 / /srv/settings rw - tmpfs tmpfs rw", (false, false)),
            ("90 40 0:71 / /srv/settings ro - tmpfs tmpfs rw", (true, false)),
            (
                "90 40 0:71 / /home/alex/.config rw,errors=ro-later - ext4 /dev/sdb1 rw",
                (false, false),
            ),
        ] {
            assert_eq!(read(&format!("{DESKTOP}{line}\n"), 90), expected, "{line}");
        }
        for id in [24, 25, 31, 40] {
            assert_eq!(read(DESKTOP, id), (false, false), "{id}");
        }
    }

    #[test]
    fn lines_that_are_not_mounts_are_passed_over() {
        assert_eq!(read_mounts(DESKTOP.as_bytes()).len(), 4);
        for line in [
            "",
            "x 1 0:1 / / rw - btrfs a rw",
            "1 2 0:1 / /",
            "1 2 0:1 / / rw shared:1",
        ] {
            assert_eq!(read_mount(line.as_bytes()), None, "{line}");
        }
    }

    #[test]
    fn a_cover_may_hold_links_and_the_places_of_mounts_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        let mount = |point: &str| Mount {
            id: 1,
            whole_filesystem: true,
            point: folder.join(point),
            read_only: true,
            kind: b"tmpfs".to_vec(),
        };
        let mounts = [mount(""), mount("git"), mount("tools/pip/pip.conf")];
        assert!(shows_only_mounts(folder, &mounts));
        fs::create_dir(folder.join("git")).unwrap();
        fs::create_dir_all(folder.join("tools/pip")).unwrap();
        symlink("/nowhere", folder.join("npmrc")).unwrap();
        assert!(shows_only_mounts(folder, &mounts));
        fs::create_dir(folder.join("git-lfs")).unwrap();
        assert!(!shows_only_mounts(folder, &mounts));
        assert!(!shows_only_mounts(&folder.join("missing"), &mounts));
    }

    #[test]
    fn a_folder_that_is_only_missing_is_not_covered() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join(crate::PERSON_CONFIG_DIR);
        for home in [Some(root.path()), None] {
            assert!(!is_covered(&settings, home));
        }
        fs::create_dir_all(&settings).unwrap();
        assert!(!is_covered(&settings, Some(root.path())));
    }

    proptest! {
        #[test]
        fn a_mount_is_read_whatever_its_path_and_tags_are(
            id in any::<u64>(),
            path in proptest::collection::vec(1u8.., 0..40),
            tags in proptest::collection::vec("[a-z]{1,9}:[0-9]{1,4}", 0..4),
            (per_mount, shared) in any::<(bool, bool)>(),
        ) {
            let mut point = b"/".to_vec();
            point.extend(path);
            let mut line = format!("{id} 7 0:71 / ").into_bytes();
            for byte in &point {
                if b" \t\n\\#".contains(byte) {
                    let mut escaped = String::new();
                    write!(escaped, "\\{byte:03o}").unwrap();
                    line.extend(escaped.into_bytes());
                } else {
                    line.push(*byte);
                }
            }
            let word = |read_only| if read_only { "ro" } else { "rw" };
            line.extend(format!(" {},nosuid ", word(per_mount)).into_bytes());
            for tag in tags {
                line.extend(format!("{tag} ").into_bytes());
            }
            line.extend(format!("- tmpfs none {},size=4k", word(shared)).into_bytes());
            let read = read_mount(&line).unwrap();
            prop_assert_eq!(read.id, id);
            prop_assert_eq!(read.point.as_os_str().as_bytes(), point.as_slice());
            prop_assert_eq!(read.read_only, per_mount || shared);
            prop_assert_eq!(read.kind, b"tmpfs");
        }
    }
}
