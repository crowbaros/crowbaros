// SPDX-License-Identifier: MIT
//! The machine's time zone as the system keeps it: a link at [`LOCALTIME`]
//! into the zones [`ZONEINFO_DIR`] holds. The root helper writes the link and
//! `crowbar-actions` reads it, both by the rules here.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// The link that names the machine's time zone, which every program reads.
pub const LOCALTIME: &str = "/etc/localtime";

/// Where the system's time zones are, each a file named for its zone.
pub const ZONEINFO_DIR: &str = "/usr/share/zoneinfo";

/// The zone Base ships, and the one a machine with no [`LOCALTIME`] is in.
pub const UTC: &str = "UTC";

/// The longest zone name, in bytes.
pub const MAX_ZONE_BYTES: usize = 64;

/// Whether `name` is written as a time zone is: one or more parts joined by
/// `/`, each of ASCII letters, digits, `_`, `+` and `-` and starting with a
/// letter. Such a name never leaves [`ZONEINFO_DIR`] or reads as an option.
/// `posix/` and `right/` hold second copies of every zone, and the second
/// counts leap seconds, so neither is a zone's name.
pub fn is_valid_zone_name(name: &str) -> bool {
    name.len() <= MAX_ZONE_BYTES
        && !name.starts_with("posix/")
        && !name.starts_with("right/")
        && name.split('/').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b))
        })
}

/// The bytes of the zone named `name` under `zoneinfo`, or `None` when the
/// name is not a zone's or the file there is not one.
pub fn read_zone(zoneinfo: &Path, name: &str) -> Option<Vec<u8>> {
    const MAX_ZONE_FILE: u64 = 256 * 1024;
    if !is_valid_zone_name(name) {
        return None;
    }
    let path = zoneinfo.join(name);
    if !std::fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_ZONE_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.starts_with(b"TZif") && bytes.len() as u64 <= MAX_ZONE_FILE).then_some(bytes)
}

/// The zone the link at `localtime` names, or `None` when it is no link into
/// [`ZONEINFO_DIR`]. A machine with nothing at `localtime` is in [`UTC`].
pub fn linked_zone(localtime: &Path) -> Option<String> {
    let target = match std::fs::read_link(localtime) {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(UTC.to_owned()),
        Err(_) => return None,
    };
    let absolute = localtime.parent()?.join(target);
    let mut resolved = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            part => resolved.push(part),
        }
    }
    let name = resolved.strip_prefix(ZONEINFO_DIR).ok()?.to_str()?;
    is_valid_zone_name(name).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::os::unix::fs::symlink;

    proptest! {
        #[test]
        fn a_valid_name_stays_inside_the_zones_and_is_never_an_option(name in "[A-Za-z0-9_+./-]{0,70}") {
            if is_valid_zone_name(&name) {
                let path = Path::new(ZONEINFO_DIR).join(&name);
                prop_assert!(path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_))));
                prop_assert!(path.starts_with(ZONEINFO_DIR) && path != Path::new(ZONEINFO_DIR));
                prop_assert!(!name.starts_with('-') && !name.starts_with('/'));
                prop_assert!(!name.starts_with("right/") && !name.starts_with("posix/"));
            }
        }

        #[test]
        fn a_name_with_any_other_character_is_refused(
            before in "[A-Z][a-z]{0,8}",
            other in "[^A-Za-z0-9_+/-]",
            after in "[a-z]{0,8}",
        ) {
            let name = format!("{before}{other}{after}");
            prop_assert!(!is_valid_zone_name(&name));
        }

        #[test]
        fn the_zone_a_link_names_is_the_one_it_was_made_for(
            name in "[A-Z][a-z]{1,8}(/[A-Z][A-Za-z_+-]{1,10}){0,2}",
        ) {
            let dir = tempfile::tempdir().unwrap();
            let link = dir.path().join("localtime");
            symlink(Path::new(ZONEINFO_DIR).join(&name), &link).unwrap();
            prop_assert_eq!(linked_zone(&link), Some(name));
        }
    }

    #[test]
    fn the_names_zones_have_are_valid() {
        for name in [
            "UTC",
            "America/New_York",
            "America/Argentina/Buenos_Aires",
            "America/Port-au-Prince",
            "Etc/GMT+12",
            "EST5EDT",
        ] {
            assert!(is_valid_zone_name(name), "{name}");
        }
        for name in [
            "",
            "/",
            "Europe/",
            "/Europe",
            "Europe//Paris",
            "../passwd",
            "Europe/../UTC",
            "-UTC",
        ] {
            assert!(!is_valid_zone_name(name), "{name:?}");
        }
    }

    #[test]
    fn only_a_zone_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Europe")).unwrap();
        std::fs::write(dir.path().join("Europe/Paris"), b"TZif2 and the rest").unwrap();
        std::fs::write(dir.path().join("leapseconds"), b"# not a zone").unwrap();
        assert_eq!(
            read_zone(dir.path(), "Europe/Paris").as_deref(),
            Some(b"TZif2 and the rest".as_slice())
        );
        for name in ["leapseconds", "Europe", "Europe/Rome", "Europe/../Europe/Paris"] {
            assert_eq!(read_zone(dir.path(), name), None, "{name}");
        }
    }

    #[test]
    fn a_link_elsewhere_or_a_file_names_no_zone_and_nothing_there_is_utc() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("localtime");
        assert_eq!(linked_zone(&link).as_deref(), Some(UTC));
        symlink("/etc/passwd", &link).unwrap();
        assert_eq!(linked_zone(&link), None);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, b"TZif").unwrap();
        assert_eq!(linked_zone(&link), None);
    }

    #[test]
    fn a_relative_link_is_read_from_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("localtime");
        let up = "../".repeat(dir.path().components().count() + 2);
        symlink(format!("{up}usr/share/zoneinfo/Asia/Tokyo"), &link).unwrap();
        assert_eq!(linked_zone(&link).as_deref(), Some("Asia/Tokyo"));
    }
}
