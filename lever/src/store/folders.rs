use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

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
