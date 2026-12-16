use rusqlite::{Connection, params};

const ENTRY_BYTES: usize = crowbar_ipc::frames::DEFAULT_MAX_FRAME;
const SAVED_BYTES: usize = 4 * ENTRY_BYTES;
const SAVED_ENTRIES: i64 = 256;

pub(crate) struct Catalogs<'a>(pub(super) &'a Connection);

impl Catalogs<'_> {
    pub(crate) fn read(&self, mut visit: impl FnMut(String, String, [u8; 32], &[u8])) -> Result<(), String> {
        let mut statement = self
            .0
            .prepare(
                "SELECT instance, cwd, fingerprint, offers FROM harness_catalogs
                      WHERE length(offers) <= ?1 ORDER BY rowid DESC LIMIT ?2",
            )
            .map_err(|e| format!("could not read saved harness catalogs: {e}"))?;
        let mut rows = statement
            .query([ENTRY_BYTES as i64, SAVED_ENTRIES])
            .map_err(|e| format!("could not read saved harness catalogs: {e}"))?;
        let mut budget = SAVED_BYTES;
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("could not read saved harness catalog: {e}"))?
        {
            if let (Ok(instance), Ok(dir), Ok(key), Ok(payload)) = (row.get(0), row.get(1), row.get(2), row.get_ref(3))
                && let Ok(bytes) = payload.as_blob()
            {
                let Some(remaining) = budget.checked_sub(bytes.len()) else {
                    break;
                };
                budget = remaining;
                visit(instance, dir, key, bytes);
            }
        }
        Ok(())
    }

    pub(crate) fn save(&self, instance: &str, dir: &str, fingerprint: &[u8; 32], offers: &[u8]) -> Result<(), String> {
        if offers.len() > ENTRY_BYTES {
            return self.forget(instance, Some(dir));
        }
        let failed = |e| format!("could not save harness catalog: {e}");
        let tx = self.0.unchecked_transaction().map_err(failed)?;
        tx.execute(
            "INSERT OR REPLACE INTO harness_catalogs (instance, cwd, fingerprint, offers) VALUES (?1, ?2, ?3, ?4)",
            params![instance, dir, fingerprint, offers],
        )
        .map_err(failed)?;
        tx.execute(
            "WITH recent AS (
                SELECT rowid AS id, row_number() OVER newest AS position,
                       sum(length(offers)) OVER newest AS total
                FROM harness_catalogs WINDOW newest AS (ORDER BY rowid DESC)
             )
             DELETE FROM harness_catalogs WHERE rowid IN
                (SELECT id FROM recent WHERE position > ?1 OR total > ?2)",
            params![SAVED_ENTRIES, SAVED_BYTES as i64],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
    }

    pub(crate) fn forget(&self, instance: &str, dir: Option<&str>) -> Result<(), String> {
        self.0
            .execute(
                "DELETE FROM harness_catalogs WHERE instance = ?1 AND (?2 IS NULL OR cwd = ?2)",
                params![instance, dir],
            )
            .map_err(|e| format!("could not remove harness catalog: {e}"))?;
        Ok(())
    }

    pub(crate) fn retain_version(&self, instance: &str, fingerprint: &[u8; 32]) -> Result<(), String> {
        self.0
            .execute(
                "DELETE FROM harness_catalogs WHERE instance = ?1 AND fingerprint <> ?2",
                params![instance, fingerprint],
            )
            .map_err(|e| format!("could not remove stale harness catalogs: {e}"))?;
        Ok(())
    }
}
