// SPDX-License-Identifier: MIT
//! Telling a place that is not there from one a sandbox's mount hides.

use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
use rustix::io::Errno;
use std::{
    ffi::OsString,
    fs::{self, DirEntry},
    io::ErrorKind,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

const MOUNTS: &str = "/proc/self/mountinfo";
const MOST_LINKS: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mount {
    id: u64,
    point: PathBuf,
    read_only: bool,
    temporary: bool,
}

/// Whether a sandbox hides `path`, the person's settings folder or file, from
/// this process behind a mount, so that finding nothing there says nothing
/// about what the person has.
///
/// Links are followed first, even one that leads nowhere. A whole temporary
/// filesystem without `path` is a cover when it is read-only, or mounted on
/// `path` or the folder it belongs in. So is a read-only mount, or a temporary
/// filesystem mounted on either, when nothing of its own can be seen in it.
/// Links, the places of other mounts and the folders leading to those are not
/// its own, but a link in `path` to something that can be reached is. Nothing
/// else is a cover, nor is a mount this process cannot read about.
pub fn is_covered(path: &Path) -> bool {
    let settings = follow(path, MOST_LINKS);
    let (Some((nearest, id)), Ok(table)) = (nearest_place(&settings), fs::read(MOUNTS)) else {
        return false;
    };
    let mounts = read_mounts(&table);
    mounts.iter().rfind(|mount| mount.id == id).is_some_and(|mount| {
        let made_for_settings = settings.ancestors().take(2).any(|place| place == mount.point);
        let temporary = mount.temporary && (mount.read_only || made_for_settings);
        let shows_nothing = || {
            nearest
                .ancestors()
                .take_while(|place| place.starts_with(&mount.point))
                .all(|place| shows_only_mounts(place, &settings, &mounts))
        };
        (temporary && nearest != settings) || ((temporary || mount.read_only) && shows_nothing())
    })
}

fn follow(path: &Path, links: usize) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let (Some(folder), Some(name)) = (path.parent(), path.components().next_back()) else {
        return path.to_owned();
    };
    match fs::read_link(path) {
        Ok(target) if links > 0 => follow(&folder.join(target), links - 1),
        _ => follow(folder, links).join(name),
    }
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

fn shows_only_mounts(folder: &Path, settings: &Path, mounts: &[Mount]) -> bool {
    let shows_only_mounts_or_links = |entry: DirEntry| {
        let place = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            !(place.starts_with(settings) && place.exists())
        } else {
            mounts.iter().any(|mount| mount.point == place) || shows_only_mounts(&place, settings, mounts)
        }
    };
    mounts.iter().any(|mount| mount.point.starts_with(folder))
        && match fs::read_dir(folder) {
            Ok(mut entries) => entries.all(|entry| entry.is_ok_and(shows_only_mounts_or_links)),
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
    let kind = filesystem.next()?;
    let shared = filesystem.nth(1).unwrap_or_default();
    Some(Mount {
        id,
        point: OsString::from_vec(point).into(),
        read_only: read_only(options) || read_only(shared),
        temporary: kind == b"tmpfs" && root == b"/",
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

    const DESKTOP: &str = "\
24 1 0:22 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@
25 24 0:5 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw
31 24 0:26 / /tmp rw,nosuid,nodev shared:9 - tmpfs tmpfs rw,size=16G
40 24 0:22 /@home /home rw,relatime shared:20 - btrfs /dev/nvme0n1p2 rw,ssd,subvol=/@home
";

    #[test]
    fn a_mount_is_read_only_or_a_whole_temporary_filesystem() {
        for (line, expected) in [
            ("90 40 0:71 / /srv/a ro,nosuid - tmpfs tmpfs rw,mode=755", (true, true)),
            ("90 40 0:71 / /srv/a rw,nosuid - tmpfs tmpfs ro,size=0k", (true, true)),
            ("90 40 0:71 / /srv/a rw - tmpfs tmpfs rw", (false, true)),
            (
                "90 40 0:26 /setup/deny2 /home/alex/.config ro - tmpfs tmpfs rw",
                (true, false),
            ),
            ("90 40 0:26 /empty /srv/a rw - tmpfs tmpfs rw", (false, false)),
            (
                "90 40 0:22 /empty /srv/a ro master:3 propagate_from:2 - btrfs /dev/sda rw",
                (true, false),
            ),
            (
                "90 40 8:2 / /srv/a rw,errors=ro-later - ext4 /dev/sdb1 rw",
                (false, false),
            ),
        ] {
            let mount = read_mount(line.as_bytes()).unwrap();
            assert_eq!((mount.read_only, mount.temporary), expected, "{line}");
        }
        for mount in read_mounts(DESKTOP.as_bytes()) {
            assert!(!mount.read_only, "{mount:?}");
            assert_eq!(mount.temporary, mount.point == Path::new("/tmp"), "{mount:?}");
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
    fn a_cover_may_hold_links_and_the_places_of_mounts_and_the_way_to_them() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        let mount = |point: &str| Mount {
            id: 1,
            point: folder.join(point),
            read_only: true,
            temporary: true,
        };
        let mounts = [mount(""), mount("git"), mount("tools/pip/pip.conf")];
        let settings = folder.join("crowbaros");
        assert!(shows_only_mounts(folder, &settings, &mounts));
        fs::create_dir(folder.join("git")).unwrap();
        fs::create_dir_all(folder.join("tools/pip")).unwrap();
        symlink("/nowhere", folder.join("npmrc")).unwrap();
        assert!(shows_only_mounts(folder, &settings, &mounts));
        fs::write(folder.join("git/config"), "").unwrap();
        assert!(shows_only_mounts(folder, &settings, &mounts));
        for other in ["git-lfs", "tools/npm", "tools/pip/cache"] {
            fs::create_dir(folder.join(other)).unwrap();
            assert!(!shows_only_mounts(folder, &settings, &mounts), "{other}");
            fs::remove_dir(folder.join(other)).unwrap();
        }
        assert!(!shows_only_mounts(&folder.join("missing"), &settings, &mounts));
    }

    #[test]
    fn a_link_in_the_settings_is_something_seen_only_while_it_leads_somewhere() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join("crowbaros");
        fs::create_dir(&settings).unwrap();
        let mounts = [Mount {
            id: 1,
            point: settings.clone(),
            read_only: true,
            temporary: false,
        }];
        symlink("../spelling.json", settings.join("spelling.json")).unwrap();
        assert!(shows_only_mounts(&settings, &settings, &mounts));
        fs::write(root.path().join("spelling.json"), "").unwrap();
        assert!(!shows_only_mounts(&settings, &settings, &mounts));
        assert!(shows_only_mounts(&settings, &root.path().join("other"), &mounts));
    }

    #[test]
    fn a_link_is_followed_to_the_place_it_names_even_when_nothing_is_there() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let config = home.join(".config");
        fs::create_dir(home.join("dot")).unwrap();
        symlink("dot", home.join("linked")).unwrap();
        symlink("linked/last", home.join("chain")).unwrap();
        for (target, expected) in [
            ("dot/config", "dot/config"),
            ("linked/config", "dot/config"),
            ("linked/../other", "other"),
            ("gone/config", "gone/config"),
            ("chain", "dot/last"),
        ] {
            symlink(target, &config).unwrap();
            assert_eq!(
                follow(&config.join("crowbaros"), MOST_LINKS),
                home.join(expected).join("crowbaros"),
                "{target}"
            );
            fs::remove_file(&config).unwrap();
        }
        symlink(".config", &config).unwrap();
        assert!(!is_covered(&config.join("crowbaros")));
    }

    #[test]
    fn a_folder_that_is_only_missing_is_not_covered() {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join(crate::PERSON_CONFIG_DIR);
        assert!(!is_covered(&settings));
        fs::create_dir_all(&settings).unwrap();
        assert!(!is_covered(&settings));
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
            prop_assert!(read.temporary);
        }
    }
}
