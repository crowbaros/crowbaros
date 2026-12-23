use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(crate) fn parts(path: &Path) -> (u64, u64, u128) {
    let folder = path.symlink_metadata().unwrap();
    let created = folder.created().unwrap().duration_since(UNIX_EPOCH).unwrap();
    (folder.dev(), folder.ino(), created.as_nanos())
}

pub(crate) fn other_mount(device: u64) -> u64 {
    if device == 240 { 241 } else { 240 }
}

pub(crate) fn save_earlier_identities(database: &Path, mounted: &Path, device: u64) {
    let identity = crowbar_protocol::lever::DirectoryIdentity::at(mounted).unwrap().0;
    let now = format!("{}:", identity.split_once(':').unwrap().0);
    let before = format!("{device}:");
    let db = rusqlite::Connection::open(database).unwrap();
    for (table, column) in [
        ("project_folders", "identity"),
        ("project_copies", "source_identity"),
        ("thread_launches", "folder_identity"),
        ("thread_forks", "folder_identity"),
        ("task_groups", "folder_id"),
        ("promotions", "folder_id"),
        ("thread_sides", "folder_id"),
    ] {
        db.execute(
            &format!("UPDATE {table} SET {column}=replace({column},?1,?2) WHERE {column} LIKE ?1||'%'"),
            [&now, &before],
        )
        .unwrap();
    }
    for (table, column) in [("project_copies", "details"), ("projects", "trusted_setup")] {
        db.execute(
            &format!("UPDATE {table} SET {column}=replace({column},'\"identity\":\"'||?1,'\"identity\":\"'||?2)"),
            [&now, &before],
        )
        .unwrap();
    }
    db.execute_batch(
        "UPDATE thread_launches SET folder_fingerprint=randomblob(32);
         UPDATE thread_forks SET folder_fingerprint=randomblob(32) WHERE folder_fingerprint IS NOT NULL;
         UPDATE meta SET value='55' WHERE key='schema_version';",
    )
    .unwrap();
}
