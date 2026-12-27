use super::{Book, DirectoryIdentity, Errno, File, MetadataExt, Mode, OFlags, OsStr, Place, Trouble, openat};
use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension, params};
use std::io;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Identity {
    Local([u8; 28]),
    Earlier([u8; 16]),
}

impl Identity {
    pub(super) fn only_group_changed(self, saved: Option<Self>) -> bool {
        matches!((self, saved), (Self::Local(now), Some(Self::Local(then)))
            if now[..24] == then[..24] && now[24..] != then[24..])
    }
}

impl FromSql for Identity {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        if value.as_blob()?.len() == 16 {
            FromSql::column_result(value).map(Self::Earlier)
        } else {
            FromSql::column_result(value).map(Self::Local)
        }
    }
}

impl ToSql for Identity {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        match self {
            Self::Local(id) => id.to_sql(),
            Self::Earlier(id) => id.to_sql(),
        }
    }
}

fn identity(folder: u64, device: u64, inode: u64, created: Option<SystemTime>, group: u32) -> io::Result<Identity> {
    if folder != device {
        return Err(io::Error::other("A file is no longer on the project’s filesystem."));
    }
    let birth = created.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    let mut bytes = [0u8; 28];
    bytes[..8].copy_from_slice(&inode.to_le_bytes());
    bytes[8..24].copy_from_slice(&birth.map_or(0, |time| time.as_nanos()).to_le_bytes());
    bytes[24..].copy_from_slice(&group.to_le_bytes());
    Ok(Identity::Local(bytes))
}

pub(super) fn opened(folder: &File, file: &File) -> io::Result<Identity> {
    let meta = file.metadata()?;
    let (folder, device) = (folder.metadata()?.dev(), meta.dev());
    #[cfg(test)]
    let (folder, device) = super::super::tests::staging::devices(folder, device);
    identity(
        folder,
        device,
        meta.ino(),
        meta.created().ok(),
        crate::project::entries::group_id(&meta),
    )
}

pub(super) fn at(place: &Place, name: &OsStr) -> Result<Option<Identity>, Trouble> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match openat(&place.folder, name, flags, Mode::empty()) {
        Ok(fd) => Ok(Some(opened(&place.folder, &File::from(fd))?)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn earlier_inode(saved: Option<Identity>, actual: Option<Identity>) -> bool {
    matches!((saved, actual), (Some(Identity::Earlier(earlier)), Some(Identity::Local(now))) if earlier[8..] == now[..8])
}

#[derive(Default)]
pub(super) struct Progress {
    pub(super) folder: Option<String>,
    pub(super) original: Option<Identity>,
    pub(super) created: Option<Identity>,
    pub(super) written: bool,
}

impl Progress {
    pub(super) fn begin(conn: &Connection, point: &str, path: &str) -> rusqlite::Result<()> {
        conn.prepare_cached("INSERT INTO restore_steps(point,path) VALUES (?1,?2)")?
            .execute(params![point, path])?;
        Ok(())
    }

    pub(super) fn save(&self, book: &Book, point: &str, path: &str, folder: &File) -> Result<(), Trouble> {
        let identity = DirectoryIdentity::of(folder)?;
        let tx = book.conn.unchecked_transaction()?;
        let rows = tx
            .prepare_cached("UPDATE restore_steps SET original=?3,created=?4 WHERE point=?1 AND path=?2")?
            .execute(params![point, path, self.original, self.created])?;
        if rows != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        tx.prepare_cached("INSERT INTO restore_folders(point,path,identity) VALUES (?1,?2,?3)")?
            .execute(params![point, path, identity.0])?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn mark_written(book: &Book, point: &str, path: &str) -> rusqlite::Result<()> {
        let rows = book
            .conn
            .prepare_cached("UPDATE restore_steps SET written=1 WHERE point=?1 AND path=?2")?
            .execute(params![point, path])?;
        if rows != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    }

    pub(super) fn load(book: &Book, point: &str, path: &str) -> rusqlite::Result<Option<Self>> {
        book.conn
            .prepare_cached(
                "SELECT s.original,s.created,s.written,f.identity FROM restore_steps s
                 LEFT JOIN restore_folders f USING(point,path) WHERE s.point=?1 AND s.path=?2",
            )?
            .query_row(params![point, path], |row| {
                Ok(Self {
                    original: row.get(0)?,
                    created: row.get(1)?,
                    written: row.get(2)?,
                    folder: row.get(3)?,
                })
            })
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::time::Duration;

    impl Place {
        pub(in crate::project::recovery) fn identify_swap(&mut self, temporary: &str, swapped: bool) {
            let here = at(self, &self.name).ok().unwrap();
            let beside = at(self, OsStr::new(temporary)).ok().unwrap();
            self.progress = Progress {
                folder: None,
                original: if swapped { beside } else { here },
                created: if swapped { here } else { beside },
                written: swapped && beside.is_none(),
            };
        }

        pub(in crate::project::recovery) fn save_step(&self, book: &Book, point: &str, path: &str) {
            Progress::begin(&book.conn, point, path).unwrap();
            self.progress.save(book, point, path, &self.folder).ok().unwrap();
            if self.progress.written {
                Progress::mark_written(book, point, path).unwrap();
            }
        }
    }

    #[test]
    fn a_group_change_is_visible_to_both_progress_and_file_reads() {
        use crate::project::entries::{group_fixture, group_id};
        let file = tempfile::NamedTempFile::new().unwrap();
        let folder = File::open(file.path().parent().unwrap()).unwrap();
        let before = opened(&folder, file.as_file()).unwrap();
        group_fixture::change(file.path());
        let meta = file.as_file().metadata().unwrap();
        let after = opened(&folder, file.as_file()).unwrap();
        let observed = super::super::read(&folder, file.path().file_name().unwrap(), true);
        assert_eq!(observed.group(), Some(group_id(&meta)));
        assert_ne!(observed.group(), Some(meta.gid()));
        assert_ne!(after, before);
        assert_eq!(
            after,
            identity(
                meta.dev(),
                meta.dev(),
                meta.ino(),
                meta.created().ok(),
                observed.group().unwrap()
            )
            .unwrap()
        );
    }

    proptest! {
        #[test]
        fn mounts_can_change_but_the_verified_filesystem_inode_birth_and_group_must_match(
            first in any::<u64>(), second in any::<u64>(), ino in any::<u64>(),
            birth in 1..u64::MAX, group in any::<u32>(),
        ) {
            let created = Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(birth));
            let saved = identity(first, first, ino, created, group).unwrap();
            prop_assert_eq!(identity(second, second, ino, created, group).unwrap(), saved);
            prop_assert_eq!(identity(first, second, ino, created, group).is_ok(), first == second);
            prop_assert_ne!(identity(second, second, ino ^ 1, created, group).unwrap(), saved);
            prop_assert_ne!(identity(second, second, ino, None, group).unwrap(), saved);
            prop_assert_ne!(identity(second, second, ino, created, group ^ 1).unwrap(), saved);
        }
    }
}
