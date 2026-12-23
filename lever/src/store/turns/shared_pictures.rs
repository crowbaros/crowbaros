//! The digests of the pictures the person shared, so that Lever still knows
//! a copy of one after it restarts. No picture is here, nor whose it was.

use super::Store;
use rusqlite::params;

/// How many of the pictures shared last Lever knows again.
pub(crate) const MAX_SHARED_PICTURES: usize = 4096;

/// The SHA-256 of a picture's bytes.
pub(crate) type PictureDigest = [u8; 32];

impl Store {
    /// The saved digests, the oldest first.
    pub(crate) fn shared_pictures(&self) -> Result<Vec<PictureDigest>, String> {
        let failed = |e: rusqlite::Error| format!("could not read the shared pictures' digests: {e}");
        self.conn
            .prepare("SELECT sha256 FROM shared_pictures ORDER BY seq")
            .map_err(failed)?
            .query_map([], |row| row.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Saves digests in the order given, each as the newest.
    pub(crate) fn save_shared_pictures(&self, digests: &[PictureDigest]) -> Result<(), String> {
        let failed = |e: rusqlite::Error| format!("could not save the shared pictures' digests: {e}");
        self.all_or_none("save the shared pictures' digests", || {
            let mut save = self
                .conn
                .prepare("INSERT OR REPLACE INTO shared_pictures (sha256) VALUES (?1)")
                .map_err(failed)?;
            for digest in digests {
                save.execute([digest]).map_err(failed)?;
            }
            self.conn
                .execute(
                    "DELETE FROM shared_pictures WHERE seq NOT IN
                         (SELECT seq FROM shared_pictures ORDER BY seq DESC LIMIT ?1)",
                    params![MAX_SHARED_PICTURES as i64],
                )
                .map_err(failed)?;
            Ok(())
        })
    }
}
