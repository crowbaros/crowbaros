use super::{AtFlags, Book, Errno, File, MetadataExt, OsStr, Place, Trouble, statat};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) type Identity = [u8; 16];

fn identity(device: u64, inode: u64) -> Identity {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&device.to_le_bytes());
    bytes[8..].copy_from_slice(&inode.to_le_bytes());
    bytes
}

pub(super) fn opened(file: &File) -> std::io::Result<Identity> {
    let meta = file.metadata()?;
    Ok(identity(meta.dev(), meta.ino()))
}

pub(super) fn at(place: &Place, name: &OsStr) -> Result<Option<Identity>, Trouble> {
    match statat(&place.folder, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(identity(stat.st_dev, stat.st_ino))),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[derive(Default)]
pub(super) struct Progress {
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

    pub(super) fn save(&self, book: &Book, point: &str, path: &str) -> rusqlite::Result<()> {
        let rows = book
            .conn
            .prepare_cached("UPDATE restore_steps SET original=?3,created=?4 WHERE point=?1 AND path=?2")?
            .execute(params![point, path, self.original, self.created])?;
        if rows != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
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
            .prepare_cached("SELECT original,created,written FROM restore_steps WHERE point=?1 AND path=?2")?
            .query_row(params![point, path], |row| {
                Ok(Self {
                    original: row.get(0)?,
                    created: row.get(1)?,
                    written: row.get(2)?,
                })
            })
            .optional()
    }
}
