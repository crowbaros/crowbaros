use crate::project::SavedFingerprint;
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

impl FromSql for SavedFingerprint {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::try_from(value.as_blob()?.to_vec()).map_err(|error| FromSqlError::Other(error.into()))
    }
}

impl ToSql for SavedFingerprint {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(Vec::from(*self).into())
    }
}

pub(super) fn register(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "same_folder",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let saved = ctx.get_raw(0).as_str_or_null()?;
            let current = ctx.get_raw(1).as_str_or_null()?;
            Ok(saved
                .zip(current)
                .is_some_and(|(saved, current)| crowbar_protocol::lever::same_folder(saved, current)))
        },
    )
}
