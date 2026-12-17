use super::*;

#[test]
fn the_saved_catalog_keeps_recent_folders_within_a_storage_and_restore_budget() {
    let store = store_in_temp("catalog-budget");
    let folder = store.path().parent().unwrap().to_owned();
    let catalogs = store.catalogs();
    let key = [0u8; 32];
    let saved = || {
        let mut folders = Vec::new();
        catalogs.read(|_, cwd, _, _| folders.push(cwd)).unwrap();
        folders
    };
    for index in 0..256 {
        catalogs
            .save("one", &format!("/work/{index}"), &key, b"offers")
            .unwrap();
    }
    catalogs.save("one", "/work/0", &key, b"refreshed").unwrap();
    catalogs.save("two", "/new", &key, b"fresh").unwrap();
    let rows = saved();
    assert_eq!(rows.len(), 256);
    assert!(rows.iter().any(|row| row == "/work/0"));
    assert!(!rows.iter().any(|row| row == "/work/1"));
    let payload = vec![1; 4 * 1024 * 1024];
    for index in 0..5 {
        catalogs
            .save("third", &format!("/large/{index}"), &key, &payload)
            .unwrap();
    }
    assert_eq!(saved(), ["/large/4", "/large/3", "/large/2", "/large/1"]);
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM harness_catalogs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 4);
    store
        .conn
        .execute(
            "INSERT INTO harness_catalogs(instance,cwd,fingerprint,offers) VALUES('third','/large/5',?1,zeroblob(?2))",
            params![key, i64::try_from(payload.len()).unwrap()],
        )
        .unwrap();
    assert_eq!(saved(), ["/large/5", "/large/4", "/large/3", "/large/2"]);
    catalogs
        .save("third", "/large/4", &key, &vec![1; payload.len() + 1])
        .unwrap();
    assert!(!saved().iter().any(|row| row == "/large/4"));
    store.close().unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}
